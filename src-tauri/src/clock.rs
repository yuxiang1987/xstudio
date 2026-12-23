use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

use crate::commands::error::{AppError, AppErrorCode};

const NS_PER_SEC: f64 = 1_000_000_000.0;
const MIN_PAUSE_DURATION_SEC: f64 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecorderPhase {
    Idle,
    Countdown,
    Recording,
    Paused,
    Stopped,
}

#[derive(Debug)]
struct ClockInner {
    phase: RecorderPhase,
    start_instant: Option<Instant>,
    pause_began: Option<Instant>,
    total_paused_ns: u64,
    final_duration_ns: u64,
}

impl Default for ClockInner {
    fn default() -> Self {
        Self {
            phase: RecorderPhase::Idle,
            start_instant: None,
            pause_began: None,
            total_paused_ns: 0,
            final_duration_ns: 0,
        }
    }
}

/// 单调录制时钟与五态状态机，以 WGC 首帧到达时刻作为 `t = 0` 锚点。
#[derive(Debug, Default)]
pub struct RecordingClock {
    inner: RwLock<ClockInner>,
    drain_audio_on_resume: AtomicBool,
    resume_epoch: AtomicU64,
}

fn invalid_transition(message: impl Into<String>) -> AppError {
    AppError {
        code: AppErrorCode::InvalidStateTransition,
        message: message.into(),
        detail: None,
    }
}

impl RecordingClock {
    #[allow(dead_code)] // 供单测与 P1-T2 构造使用
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(dead_code)] // 供单测与 P1-T2 状态查询使用
    pub fn phase(&self) -> RecorderPhase {
        self.inner.read().phase
    }

    pub fn is_anchored(&self) -> bool {
        self.inner.read().start_instant.is_some()
    }

    /// 仅在 `Recording` 态且尚未锚定时以首帧到达时刻锚定 `t = 0`。
    pub fn anchor_first_frame(&self, frame_instant: Instant) -> bool {
        let mut inner = self.inner.write();
        if inner.phase == RecorderPhase::Recording && inner.start_instant.is_none() {
            inner.start_instant = Some(frame_instant);
            true
        } else {
            false
        }
    }

    /// 将单调时刻换算为扣除暂停时长后的录制纳秒时间戳。
    /// 非 `Recording` 态或尚未锚定首帧返回 `None`；早于等于首帧时刻返回 `Some(0)`。
    pub fn sample_pts_ns(&self, event_instant: Instant) -> Option<u64> {
        let inner = self.inner.read();
        if inner.phase != RecorderPhase::Recording {
            return None;
        }
        let start = inner.start_instant?;
        if event_instant <= start {
            return Some(0);
        }
        let raw_ns = event_instant.duration_since(start).as_nanos() as u64;
        Some(raw_ns.saturating_sub(inner.total_paused_ns))
    }

    #[allow(dead_code)]
    pub fn sample_pts_sec(&self, event_instant: Instant) -> Option<f64> {
        self.sample_pts_ns(event_instant)
            .map(|ns| ns as f64 / NS_PER_SEC)
    }

    pub fn enter_countdown(&self) -> Result<(), AppError> {
        let mut inner = self.inner.write();
        if inner.phase != RecorderPhase::Idle {
            return Err(invalid_transition("仅允许在空闲态进入倒计时"));
        }
        inner.phase = RecorderPhase::Countdown;
        Ok(())
    }

    pub fn cancel_countdown(&self) -> Result<(), AppError> {
        let mut inner = self.inner.write();
        if inner.phase != RecorderPhase::Countdown {
            return Err(invalid_transition("当前不处于倒计时状态，无法取消"));
        }
        inner.phase = RecorderPhase::Idle;
        Ok(())
    }

    pub fn begin_recording(&self) -> Result<(), AppError> {
        let mut inner = self.inner.write();
        if !matches!(inner.phase, RecorderPhase::Idle | RecorderPhase::Countdown) {
            return Err(invalid_transition("仅允许从空闲态或倒计时态开始录制"));
        }
        inner.phase = RecorderPhase::Recording;
        inner.start_instant = None;
        inner.pause_began = None;
        inner.total_paused_ns = 0;
        inner.final_duration_ns = 0;
        self.drain_audio_on_resume.store(false, Ordering::Release);
        self.resume_epoch.store(0, Ordering::Release);
        Ok(())
    }

    pub fn pause(&self) -> Result<(), AppError> {
        self.pause_at(Instant::now())
    }

    pub fn pause_at(&self, now: Instant) -> Result<(), AppError> {
        let mut inner = self.inner.write();
        if inner.phase != RecorderPhase::Recording {
            return Err(invalid_transition("仅允许在录制态暂停"));
        }
        let Some(start) = inner.start_instant else {
            return Err(invalid_transition("尚未捕获首帧画面，无法暂停录制"));
        };
        let elapsed_ns = now
            .saturating_duration_since(start)
            .as_nanos()
            .saturating_sub(inner.total_paused_ns as u128) as u64;
        if (elapsed_ns as f64 / NS_PER_SEC) <= MIN_PAUSE_DURATION_SEC {
            return Err(invalid_transition("录制时长不足 0.1 秒，暂不允许暂停"));
        }
        inner.phase = RecorderPhase::Paused;
        inner.pause_began = Some(now);
        Ok(())
    }

    pub fn resume(&self) -> Result<(), AppError> {
        self.resume_at(Instant::now())
    }

    pub fn resume_at(&self, now: Instant) -> Result<(), AppError> {
        let mut inner = self.inner.write();
        if inner.phase != RecorderPhase::Paused {
            return Err(invalid_transition("仅允许在暂停态恢复录制"));
        }
        if let Some(began) = inner.pause_began.take() {
            let paused_ns = now.saturating_duration_since(began).as_nanos() as u64;
            inner.total_paused_ns = inner.total_paused_ns.saturating_add(paused_ns);
        }
        inner.phase = RecorderPhase::Recording;
        self.drain_audio_on_resume.store(true, Ordering::Release);
        self.resume_epoch.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    #[allow(dead_code)] // 保留单消费布尔标志以兼容既有单测；多路音频线程使用 resume_epoch 避免竞争
    pub fn take_audio_drain_flag(&self) -> bool {
        self.drain_audio_on_resume.swap(false, Ordering::AcqRel)
    }

    /// 每次从暂停态恢复录制时单调递增，供麦克风与回环双线程各自独立排空硬件残留旧包。
    pub fn resume_epoch(&self) -> u64 {
        self.resume_epoch.load(Ordering::Acquire)
    }

    pub fn stop(&self) -> Result<u64, AppError> {
        self.stop_at(Instant::now())
    }

    pub fn stop_at(&self, now: Instant) -> Result<u64, AppError> {
        let mut inner = self.inner.write();
        let end_instant = match inner.phase {
            RecorderPhase::Recording => now,
            RecorderPhase::Paused => inner.pause_began.unwrap_or(now),
            _ => return Err(invalid_transition("仅允许在录制态或暂停态停止录制")),
        };
        let duration_ns = match inner.start_instant {
            Some(start) => {
                let raw_ns = end_instant.saturating_duration_since(start).as_nanos() as u64;
                raw_ns.saturating_sub(inner.total_paused_ns)
            }
            None => 0,
        };
        inner.phase = RecorderPhase::Stopped;
        inner.pause_began = None;
        inner.final_duration_ns = duration_ns;
        Ok(duration_ns)
    }

    pub fn final_duration_ns(&self) -> u64 {
        self.inner.read().final_duration_ns
    }

    pub fn final_duration_sec(&self) -> f64 {
        self.final_duration_ns() as f64 / NS_PER_SEC
    }

    pub fn reset_to_idle(&self) {
        let mut inner = self.inner.write();
        *inner = ClockInner::default();
        self.drain_audio_on_resume.store(false, Ordering::Release);
        self.resume_epoch.store(0, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn phase_transitions_and_invalid_guards() {
        let clock = RecordingClock::new();
        assert_eq!(clock.phase(), RecorderPhase::Idle);
        assert_eq!(
            clock.cancel_countdown().unwrap_err().code,
            AppErrorCode::InvalidStateTransition
        );
        assert_eq!(
            clock.stop().unwrap_err().code,
            AppErrorCode::InvalidStateTransition
        );

        clock.enter_countdown().unwrap();
        assert_eq!(clock.phase(), RecorderPhase::Countdown);
        assert_eq!(
            clock.enter_countdown().unwrap_err().code,
            AppErrorCode::InvalidStateTransition
        );

        clock.cancel_countdown().unwrap();
        assert_eq!(clock.phase(), RecorderPhase::Idle);

        clock.enter_countdown().unwrap();
        clock.begin_recording().unwrap();
        assert_eq!(clock.phase(), RecorderPhase::Recording);
        assert!(!clock.is_anchored());

        clock.stop().unwrap();
        assert_eq!(clock.phase(), RecorderPhase::Stopped);
        assert_eq!(clock.final_duration_ns(), 0);

        clock.reset_to_idle();
        assert_eq!(clock.phase(), RecorderPhase::Idle);
    }

    #[test]
    fn anchoring_and_sampling_before_start_return_expected() {
        let clock = RecordingClock::new();
        let t0 = Instant::now();
        assert!(!clock.anchor_first_frame(t0));
        assert_eq!(clock.sample_pts_ns(t0), None);

        clock.begin_recording().unwrap();
        assert_eq!(clock.sample_pts_ns(t0), None);

        let t1 = t0 + Duration::from_millis(50);
        assert!(clock.anchor_first_frame(t1));
        assert!(clock.is_anchored());
        // 第二次锚定不生效
        assert!(!clock.anchor_first_frame(t1 + Duration::from_millis(10)));

        // 早于或等于首帧时刻返回 Some(0)
        assert_eq!(clock.sample_pts_ns(t0), Some(0));
        assert_eq!(clock.sample_pts_ns(t1), Some(0));
        assert_eq!(
            clock.sample_pts_ns(t1 + Duration::from_millis(25)),
            Some(25_000_000)
        );
    }

    #[test]
    fn pause_requires_more_than_100ms_and_deducts_paused_time() {
        let clock = RecordingClock::new();
        let t0 = Instant::now();
        clock.begin_recording().unwrap();
        assert_eq!(
            clock.pause_at(t0).unwrap_err().code,
            AppErrorCode::InvalidStateTransition
        );

        assert!(clock.anchor_first_frame(t0));
        assert_eq!(
            clock
                .pause_at(t0 + Duration::from_millis(100))
                .unwrap_err()
                .code,
            AppErrorCode::InvalidStateTransition
        );
        assert_eq!(clock.phase(), RecorderPhase::Recording);

        clock.pause_at(t0 + Duration::from_millis(150)).unwrap();
        assert_eq!(clock.phase(), RecorderPhase::Paused);
        assert_eq!(clock.sample_pts_ns(t0 + Duration::from_millis(200)), None);
        assert!(!clock.take_audio_drain_flag());

        clock.resume_at(t0 + Duration::from_millis(650)).unwrap();
        assert_eq!(clock.phase(), RecorderPhase::Recording);
        assert!(clock.take_audio_drain_flag());
        assert!(!clock.take_audio_drain_flag());

        // 总经过 800ms，扣除 500ms 暂停，应为 300ms
        assert_eq!(
            clock.sample_pts_ns(t0 + Duration::from_millis(800)),
            Some(300_000_000)
        );
    }

    #[test]
    fn stop_from_paused_freezes_duration_at_pause_instant() {
        let clock = RecordingClock::new();
        let t0 = Instant::now();
        clock.begin_recording().unwrap();
        assert!(clock.anchor_first_frame(t0));

        clock.pause_at(t0 + Duration::from_millis(500)).unwrap();
        let frozen = clock.stop_at(t0 + Duration::from_millis(2500)).unwrap();
        assert_eq!(frozen, 500_000_000);
        assert_eq!(clock.final_duration_ns(), 500_000_000);
        assert!((clock.final_duration_sec() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn resume_epoch_increments_on_each_resume_and_resets_on_idle() {
        let clock = RecordingClock::new();
        let t0 = Instant::now();
        clock.begin_recording().unwrap();
        assert_eq!(clock.resume_epoch(), 0);
        assert!(clock.anchor_first_frame(t0));

        clock.pause_at(t0 + Duration::from_millis(200)).unwrap();
        clock.resume_at(t0 + Duration::from_millis(400)).unwrap();
        assert_eq!(clock.resume_epoch(), 1);

        clock.pause_at(t0 + Duration::from_millis(700)).unwrap();
        clock.resume_at(t0 + Duration::from_millis(900)).unwrap();
        assert_eq!(clock.resume_epoch(), 2);

        clock.reset_to_idle();
        assert_eq!(clock.resume_epoch(), 0);
    }

    #[test]
    fn multiple_pause_resume_cycles_keep_effective_pts_error_under_1ms() {
        const ONE_MS_NS: u64 = 1_000_000;

        let clock = RecordingClock::new();
        let t0 = Instant::now();
        clock.begin_recording().unwrap();
        assert_eq!(clock.sample_pts_ns(t0), None);
        assert!(clock.anchor_first_frame(t0));

        // 连续 4 次不同长度的录制段与暂停段（纯确定性时间推进，零 sleep）
        let cycles: &[(u64, u64)] = &[
            (250, 400),  // 录 250ms，暂停 400ms
            (730, 1250), // 录 730ms，暂停 1250ms
            (180, 620),  // 录 180ms，暂停 620ms
            (540, 910),  // 录 540ms，暂停 910ms
        ];

        let mut wall_ms: u64 = 0;
        let mut expected_effective_ms: u64 = 0;

        for (idx, &(active_ms, paused_ms)) in cycles.iter().enumerate() {
            wall_ms += active_ms;
            expected_effective_ms += active_ms;

            let before_pause = t0 + Duration::from_millis(wall_ms);
            let pts_before = clock.sample_pts_ns(before_pause).unwrap();
            let expected_ns = expected_effective_ms * ONE_MS_NS;
            assert!(
                pts_before.abs_diff(expected_ns) < ONE_MS_NS,
                "cycle {idx} before pause: pts={pts_before}, expected={expected_ns}"
            );
            assert_eq!(pts_before, expected_ns);

            clock.pause_at(before_pause).unwrap();
            assert_eq!(clock.phase(), RecorderPhase::Paused);
            assert_eq!(
                clock.sample_pts_ns(before_pause + Duration::from_millis(paused_ms / 2)),
                None
            );

            wall_ms += paused_ms;
            let resume_instant = t0 + Duration::from_millis(wall_ms);
            clock.resume_at(resume_instant).unwrap();
            assert_eq!(clock.phase(), RecorderPhase::Recording);
            assert_eq!(clock.resume_epoch(), (idx + 1) as u64);

            // 恢复瞬间 effective_pts 应与暂停前保持连续且误差 < 1ms
            let pts_at_resume = clock.sample_pts_ns(resume_instant).unwrap();
            assert!(
                pts_at_resume.abs_diff(expected_ns) < ONE_MS_NS,
                "cycle {idx} at resume: pts={pts_at_resume}, expected={expected_ns}"
            );
            assert_eq!(pts_at_resume, expected_ns);
        }

        // 最后再录制 300ms 后采样与停止，校验累计 effective_pts 与 final_duration_ns
        wall_ms += 300;
        expected_effective_ms += 300;
        let final_instant = t0 + Duration::from_millis(wall_ms);
        let expected_final_ns = expected_effective_ms * ONE_MS_NS;

        let final_pts = clock.sample_pts_ns(final_instant).unwrap();
        assert!(final_pts.abs_diff(expected_final_ns) < ONE_MS_NS);
        assert_eq!(final_pts, expected_final_ns);

        let final_pts_sec = clock.sample_pts_sec(final_instant).unwrap();
        assert!((final_pts_sec - (expected_effective_ms as f64 / 1000.0)).abs() < 1e-3);

        let stopped_ns = clock.stop_at(final_instant).unwrap();
        assert!(stopped_ns.abs_diff(expected_final_ns) < ONE_MS_NS);
        assert_eq!(stopped_ns, expected_final_ns);
    }
}

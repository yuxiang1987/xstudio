use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::RecvTimeoutError;
use parking_lot::RwLock;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

use crate::clock::RecordingClock;
use crate::commands::capture_cmd::PhysicalRect;
use crate::input::mouse_hook::{drain_raw_events, raw_receiver};
use crate::project::schema::{NormalizedPoint, PointerEventKind, PointerEventRecord};

const MOVE_THIN_INTERVAL_NS: u64 = 4_000_000; // 4ms
const PROBE_POLL_INTERVAL: Duration = Duration::from_millis(8); // ~120Hz
const NS_PER_SEC: f64 = 1_000_000_000.0;

/// 纯逻辑光标轨迹处理器（抽稀、按键 100% 保留、录制岛点击过滤、未钳制归一化）。
#[derive(Debug, Clone)]
pub struct CursorProcessor {
    source_rect: PhysicalRect,
    last_move_pts_ns: Option<u64>,
    last_move_pos: Option<(i32, i32)>,
    seeded: bool,
}

impl CursorProcessor {
    pub fn new(source_rect: PhysicalRect) -> Self {
        Self {
            source_rect,
            last_move_pts_ns: None,
            last_move_pos: None,
            seeded: false,
        }
    }

    pub fn map_win32_msg(msg: u32) -> Option<PointerEventKind> {
        match msg {
            WM_MOUSEMOVE => Some(PointerEventKind::Move),
            WM_LBUTTONDOWN => Some(PointerEventKind::LeftClick),
            WM_RBUTTONDOWN => Some(PointerEventKind::RightClick),
            WM_LBUTTONUP => Some(PointerEventKind::LeftUp),
            WM_RBUTTONUP => Some(PointerEventKind::RightUp),
            _ => None,
        }
    }

    pub fn normalize(&self, x: i32, y: i32) -> (NormalizedPoint, bool) {
        let src_w = self.source_rect.right.saturating_sub(self.source_rect.left).max(1) as f64;
        let src_h = self.source_rect.bottom.saturating_sub(self.source_rect.top).max(1) as f64;
        let rx = (x.saturating_sub(self.source_rect.left)) as f64 / src_w;
        let ry = (y.saturating_sub(self.source_rect.top)) as f64 / src_h;
        let in_bounds = (0.0..=1.0).contains(&rx) && (0.0..=1.0).contains(&ry);
        (NormalizedPoint { x: rx, y: ry }, in_bounds)
    }

    fn is_button_event(kind: PointerEventKind) -> bool {
        !matches!(kind, PointerEventKind::Move)
    }

    fn point_in_rect(x: i32, y: i32, rect: PhysicalRect) -> bool {
        x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
    }

    pub fn process_event(
        &mut self,
        x: i32,
        y: i32,
        kind: PointerEventKind,
        pts_ns: u64,
        island_phys_rect: Option<PhysicalRect>,
    ) -> Option<PointerEventRecord> {
        if let Some(rect) = island_phys_rect {
            if Self::is_button_event(kind) && Self::point_in_rect(x, y, rect) {
                return None;
            }
        }

        if kind == PointerEventKind::Move {
            if let (Some(last_ns), Some((lx, ly))) = (self.last_move_pts_ns, self.last_move_pos) {
                let dt_ok = pts_ns.saturating_sub(last_ns) >= MOVE_THIN_INTERVAL_NS;
                let dist_ok = x != lx || y != ly;
                if !dt_ok && !dist_ok {
                    return None;
                }
            }
            self.last_move_pts_ns = Some(pts_ns);
            self.last_move_pos = Some((x, y));
        }

        let (location, in_bounds) = self.normalize(x, y);
        Some(PointerEventRecord {
            time: pts_ns as f64 / NS_PER_SEC,
            location,
            in_bounds,
            kind,
            cursor_kind: None,
        })
    }

    /// 首帧锚定 `t = 0.0` 时生成一条起始 `move` 种子点。
    pub fn create_seed_event(&mut self, x: i32, y: i32) -> Option<PointerEventRecord> {
        if self.seeded {
            return None;
        }
        self.seeded = true;
        self.last_move_pts_ns = Some(0);
        self.last_move_pos = Some((x, y));
        let (location, in_bounds) = self.normalize(x, y);
        Some(PointerEventRecord {
            time: 0.0,
            location,
            in_bounds,
            kind: PointerEventKind::Move,
            cursor_kind: None,
        })
    }
}

#[derive(Debug, Default)]
pub struct CursorProbeResult {
    pub events: Vec<PointerEventRecord>,
    pub click_count: u64,
}

/// 120Hz 光标事件消费线程句柄。
pub struct CursorProbeHandle {
    stop_flag: Arc<AtomicBool>,
    thread: Option<JoinHandle<CursorProbeResult>>,
}

impl CursorProbeHandle {
    pub fn start(
        source_rect: PhysicalRect,
        clock: Arc<RecordingClock>,
        island_phys_rect: Arc<RwLock<Option<PhysicalRect>>>,
    ) -> Self {
        drain_raw_events();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_flag_clone = stop_flag.clone();

        let thread = thread::Builder::new()
            .name("xstudio-cursor-probe".into())
            .spawn(move || {
                let rx = raw_receiver();
                let mut processor = CursorProcessor::new(source_rect);
                let mut result = CursorProbeResult::default();
                let mut seed_attempted = false;

                let try_seed = |processor: &mut CursorProcessor,
                                result: &mut CursorProbeResult,
                                seed_attempted: &mut bool| {
                    if *seed_attempted || !clock.is_anchored() {
                        return;
                    }
                    *seed_attempted = true;
                    let mut pt = POINT::default();
                    // SAFETY: pt 为栈上有效 POINT 结构体。
                    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                        if let Some(rec) = processor.create_seed_event(pt.x, pt.y) {
                            result.events.push(rec);
                        }
                    }
                };

                while !stop_flag_clone.load(Ordering::Acquire) {
                    try_seed(&mut processor, &mut result, &mut seed_attempted);
                    match rx.recv_timeout(PROBE_POLL_INTERVAL) {
                        Ok(ev) => {
                            try_seed(&mut processor, &mut result, &mut seed_attempted);
                            let Some(kind) = CursorProcessor::map_win32_msg(ev.msg) else {
                                continue;
                            };
                            let Some(pts_ns) = clock.sample_pts_ns(ev.instant) else {
                                continue;
                            };
                            let island = *island_phys_rect.read();
                            if let Some(rec) =
                                processor.process_event(ev.x, ev.y, kind, pts_ns, island)
                            {
                                if matches!(
                                    rec.kind,
                                    PointerEventKind::LeftClick | PointerEventKind::RightClick
                                ) {
                                    result.click_count += 1;
                                }
                                result.events.push(rec);
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                result
            })
            .ok();

        Self { stop_flag, thread }
    }

    pub fn stop(mut self) -> CursorProbeResult {
        self.stop_flag.store(true, Ordering::Release);
        self.thread
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default()
    }
}

impl Drop for CursorProbeHandle {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_1080p() -> PhysicalRect {
        PhysicalRect {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 500,
        }
    }

    #[test]
    fn move_thinning_keeps_4ms_or_1px_delta_and_buttons_always_kept() {
        let mut p = CursorProcessor::new(rect_1080p());
        assert!(p
            .process_event(100, 100, PointerEventKind::Move, 0, None)
            .is_some());
        // <4ms 且位移 0px：丢弃
        assert!(p
            .process_event(100, 100, PointerEventKind::Move, 3_999_999, None)
            .is_none());
        // >=4ms 且位移 0px：保留
        assert!(p
            .process_event(100, 100, PointerEventKind::Move, 4_000_000, None)
            .is_some());
        // <4ms 且位移 1px：保留
        assert!(p
            .process_event(101, 100, PointerEventKind::Move, 4_500_000, None)
            .is_some());

        // 四类按键 100% 保留，不受抽稀影响
        for kind in [
            PointerEventKind::LeftClick,
            PointerEventKind::LeftUp,
            PointerEventKind::RightClick,
            PointerEventKind::RightUp,
        ] {
            assert!(p.process_event(101, 100, kind, 4_500_100, None).is_some());
        }
    }

    #[test]
    fn filters_button_events_inside_island_rect_but_keeps_moves() {
        let mut p = CursorProcessor::new(rect_1080p());
        let island = Some(PhysicalRect {
            left: 400,
            top: 400,
            right: 600,
            bottom: 480,
        });
        assert!(p
            .process_event(500, 440, PointerEventKind::Move, 10_000_000, island)
            .is_some());
        assert!(p
            .process_event(500, 440, PointerEventKind::LeftClick, 10_000_000, island)
            .is_none());
        assert!(p
            .process_event(500, 440, PointerEventKind::RightUp, 10_000_000, island)
            .is_none());
        // 矩形边界外（right/bottom 为开区间）保留
        assert!(p
            .process_event(600, 440, PointerEventKind::LeftClick, 10_000_000, island)
            .is_some());
    }

    #[test]
    fn normalize_does_not_clamp_and_sets_in_bounds() {
        let p = CursorProcessor::new(PhysicalRect {
            left: 100,
            top: 50,
            right: 1100,
            bottom: 550,
        });
        let (pt_in, in_b) = p.normalize(600, 300);
        assert!(in_b);
        assert!((pt_in.x - 0.5).abs() < 1e-9);
        assert!((pt_in.y - 0.5).abs() < 1e-9);

        let (pt_out, out_b) = p.normalize(1600, -50);
        assert!(!out_b);
        assert!((pt_out.x - 1.5).abs() < 1e-9);
        assert!((pt_out.y - (-0.2)).abs() < 1e-9);
    }

    #[test]
    fn create_seed_event_emits_once_at_zero() {
        let mut p = CursorProcessor::new(rect_1080p());
        let seed = p.create_seed_event(250, 125).unwrap();
        assert_eq!(seed.time, 0.0);
        assert_eq!(seed.kind, PointerEventKind::Move);
        assert!(seed.in_bounds);
        assert!(p.create_seed_event(250, 125).is_none());
    }
}

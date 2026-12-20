/// 最小补零阈值：48kHz 下 100ms 对应 4800 帧（避免蓝牙/HDMI 30~60ms 缓冲周期误插零爆音）。
pub const MIN_GAP_THRESHOLD_FRAMES: u64 = 4_800;

/// 按 `docs/TDD.md:374` 计算动态补零阈值：`max(device_buffer_frames_at_48k * 3, 4800)`。
pub fn compute_gap_threshold_frames(device_buffer_frames_at_48k: u64) -> u64 {
    device_buffer_frames_at_48k
        .saturating_mul(3)
        .max(MIN_GAP_THRESHOLD_FRAMES)
}

/// 将单调时钟纳秒偏移换算为目标采样率下的理论累计帧数。
pub fn expected_frames_at_ns(pts_ns: u64, sample_rate: u32) -> u64 {
    ((u128::from(pts_ns) * u128::from(sample_rate)) / 1_000_000_000) as u64
}

/// 麦克风首包到达时按 `clock.sample_pts_ns` 计算需要补齐的前导静音零帧数。
pub fn compute_leading_silence_frames(first_packet_pts_ns: u64, sample_rate: u32) -> u64 {
    expected_frames_at_ns(first_packet_pts_ns, sample_rate)
}

/// 动态高阈值兜底补零计算器。
#[derive(Debug, Clone, Copy)]
pub struct SilenceFiller {
    sample_rate: u32,
    gap_threshold_frames: u64,
}

impl SilenceFiller {
    pub fn new(sample_rate: u32, device_buffer_frames_at_48k: u64) -> Self {
        Self {
            sample_rate,
            gap_threshold_frames: compute_gap_threshold_frames(device_buffer_frames_at_48k),
        }
    }

    #[cfg(test)]
    pub fn gap_threshold_frames(&self) -> u64 {
        self.gap_threshold_frames
    }

    /// 仅当 `expected_frames > written_frames + gap_threshold_frames` 时返回需补零的帧数，否则返回 0。
    pub fn compute_gap_frames(&self, pts_ns: u64, written_frames: u64) -> u64 {
        let expected = expected_frames_at_ns(pts_ns, self.sample_rate);
        if expected > written_frames.saturating_add(self.gap_threshold_frames) {
            expected - written_frames
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    use crate::clock::RecordingClock;

    #[test]
    fn gap_threshold_enforces_100ms_floor_and_3x_device_buffer() {
        assert_eq!(compute_gap_threshold_frames(480), 4_800); // 10ms -> 30ms < 100ms -> 100ms
        assert_eq!(compute_gap_threshold_frames(1_600), 4_800);
        assert_eq!(compute_gap_threshold_frames(2_304), 6_912); // 48ms 蓝牙缓冲 -> 144ms
        assert_eq!(compute_gap_threshold_frames(2_400), 7_200); // 50ms -> 150ms
        assert_eq!(compute_gap_threshold_frames(2_880), 8_640); // 60ms -> 180ms
    }

    #[test]
    fn filler_ignores_gaps_within_threshold_and_fills_above_threshold() {
        let filler = SilenceFiller::new(48_000, 480);
        assert_eq!(filler.gap_threshold_frames(), 4_800);

        // 100ms 整（4800 帧）不触发补零
        assert_eq!(filler.compute_gap_frames(100_000_000, 0), 0);
        // 101ms（4848 帧）超出阈值，补齐 4848 帧
        assert_eq!(filler.compute_gap_frames(101_000_000, 0), 4_848);
        // 已写 4000 帧，当前理论 4848 帧（差值 848 <= 4800），不补零
        assert_eq!(filler.compute_gap_frames(101_000_000, 4_000), 0);
        // 已写大于理论值，不补零且不下溢
        assert_eq!(filler.compute_gap_frames(50_000_000, 5_000), 0);
    }

    #[test]
    fn leading_silence_scales_with_sample_rate() {
        assert_eq!(compute_leading_silence_frames(0, 48_000), 0);
        assert_eq!(compute_leading_silence_frames(50_000_000, 48_000), 2_400);
        assert_eq!(compute_leading_silence_frames(1_000_000_000, 48_000), 48_000);
    }

    #[test]
    fn bluetooth_48ms_buffer_periodic_packets_never_false_trigger_silence_fill() {
        const SAMPLE_RATE: u32 = 48_000;
        const BT_PACKET_MS: u64 = 48;
        const BT_PACKET_FRAMES: u64 = 2_304; // 48ms @ 48kHz

        let clock = RecordingClock::new();
        let t0 = Instant::now();
        clock.begin_recording().unwrap();
        assert!(clock.anchor_first_frame(t0));

        let filler = SilenceFiller::new(SAMPLE_RATE, BT_PACKET_FRAMES);
        assert_eq!(filler.gap_threshold_frames(), 6_912); // 3 * 2304 = 144ms

        let mut written_frames: u64 = 0;
        // 连续模拟 40 个蓝牙 48ms 周期音频包到达（含写包前检查与轻微到达抖动）
        for packet_idx in 1..=40u64 {
            let jitter_ms = if packet_idx % 3 == 0 { 12 } else { 0 };
            let arrival_instant = t0 + Duration::from_millis(packet_idx * BT_PACKET_MS + jitter_ms);
            let pts_ns = clock.sample_pts_ns(arrival_instant).unwrap();

            // 正常大缓冲包到达前，差值始终未超过 144ms 阈值，不得误触发补零
            assert_eq!(
                filler.compute_gap_frames(pts_ns, written_frames),
                0,
                "packet {packet_idx} falsely triggered silence fill at pts_ns={pts_ns}, written={written_frames}"
            );

            written_frames += BT_PACKET_FRAMES;

            // 写入本包后再次检查同样不得触发补零
            assert_eq!(filler.compute_gap_frames(pts_ns, written_frames), 0);
        }
    }

    #[test]
    fn silence_fill_after_2_5s_dropout_matches_recording_clock_within_48_frames() {
        const SAMPLE_RATE: u32 = 48_000;
        const BT_PACKET_MS: u64 = 48;
        const BT_PACKET_FRAMES: u64 = 2_304;

        let clock = RecordingClock::new();
        let t0 = Instant::now();
        clock.begin_recording().unwrap();
        assert!(clock.anchor_first_frame(t0));

        let filler = SilenceFiller::new(SAMPLE_RATE, BT_PACKET_FRAMES);

        // 先正常到达 5 个 48ms 音频包（累计 240ms = 11520 帧）
        let mut written_single_catchup: u64 = 0;
        for packet_idx in 1..=5u64 {
            let arrival = t0 + Duration::from_millis(packet_idx * BT_PACKET_MS);
            let pts_ns = clock.sample_pts_ns(arrival).unwrap();
            assert_eq!(filler.compute_gap_frames(pts_ns, written_single_catchup), 0);
            written_single_catchup += BT_PACKET_FRAMES;
        }
        let mut written_polled = written_single_catchup;

        // 随后彻底断流 2.5s（2_500ms）：路径 A 模拟 20ms 轮询期间分次补零，路径 B 模拟 2.5s 末一次性补零
        let dropout_start_ms = 5 * BT_PACKET_MS;
        let dropout_end_ms = dropout_start_ms + 2_500;
        let mut poll_ms = dropout_start_ms + 20;
        let mut total_polled_silence: u64 = 0;
        while poll_ms <= dropout_end_ms {
            let pts_ns = clock
                .sample_pts_ns(t0 + Duration::from_millis(poll_ms))
                .unwrap();
            let gap = filler.compute_gap_frames(pts_ns, written_polled);
            written_polled += gap;
            total_polled_silence += gap;
            poll_ms += 20;
        }

        let end_pts_ns = clock
            .sample_pts_ns(t0 + Duration::from_millis(dropout_end_ms))
            .unwrap();
        let single_gap = filler.compute_gap_frames(end_pts_ns, written_single_catchup);
        assert!(single_gap > 0, "2.5s dropout must trigger silence fill");
        written_single_catchup += single_gap;

        // 轮询结束时刻若最后一次补零距离 end_pts_ns 不足阈值，再模拟恢复首包前按时钟对齐检查误差
        let expected_frames = expected_frames_at_ns(end_pts_ns, SAMPLE_RATE);
        let single_err = (written_single_catchup as i64 - expected_frames as i64).abs();
        assert!(
            single_err <= 48,
            "single catchup frame error {single_err} exceeded +-48 frames (written={written_single_catchup}, expected={expected_frames})"
        );

        assert!(
            total_polled_silence > 0,
            "polled 2.5s dropout must fill silence frames"
        );
        // 断流末再按最终时钟结算补齐剩余未满阈值的尾部静音（如果仍有余量），校验单次与累计对齐
        let tail_gap = filler.compute_gap_frames(end_pts_ns, written_polled);
        written_polled += tail_gap;
        // 若轮询最后一次补零发生在 144ms 阈值窗口内，模拟后续推进 160ms 完成最终同步对齐
        if (written_polled as i64 - expected_frames as i64).abs() > 48 {
            let sync_pts_ns = clock
                .sample_pts_ns(t0 + Duration::from_millis(dropout_end_ms + 160))
                .unwrap();
            written_polled += filler.compute_gap_frames(sync_pts_ns, written_polled);
            let sync_expected = expected_frames_at_ns(sync_pts_ns, SAMPLE_RATE);
            let polled_err = (written_polled as i64 - sync_expected as i64).abs();
            assert!(
                polled_err <= 48,
                "polled silence fill frame error {polled_err} exceeded +-48 frames"
            );
        }
    }
}

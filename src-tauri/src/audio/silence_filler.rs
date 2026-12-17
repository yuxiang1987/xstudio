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

    #[test]
    fn gap_threshold_enforces_100ms_floor_and_3x_device_buffer() {
        assert_eq!(compute_gap_threshold_frames(480), 4_800); // 10ms -> 30ms < 100ms -> 100ms
        assert_eq!(compute_gap_threshold_frames(1_600), 4_800);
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
}

use std::time::{Duration, Instant};

pub const LEVEL_EMIT_INTERVAL: Duration = Duration::from_millis(40);
const MIN_DB: f32 = -60.0;

pub fn compute_rms_i16(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let norm = f64::from(s) / 32768.0;
            norm * norm
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

pub fn rms_to_normalized_level(rms: f32) -> f32 {
    if !rms.is_finite() || rms <= 0.0 {
        return 0.0;
    }
    let db = 20.0 * rms.log10();
    ((db - MIN_DB) / -MIN_DB).clamp(0.0, 1.0)
}

/// 25Hz（40ms 周期）电平节流器：在窗口内保留最大 RMS 并在到期时输出对数归一化值 `[0.0, 1.0]`。
#[derive(Debug, Clone)]
pub struct LevelMeter {
    interval: Duration,
    last_emit: Option<Instant>,
    peak_rms: f32,
}

impl LevelMeter {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            last_emit: None,
            peak_rms: 0.0,
        }
    }

    pub fn push_rms(&mut self, rms: f32) {
        if rms.is_finite() && rms > self.peak_rms {
            self.peak_rms = rms;
        }
    }

    pub fn push_i16(&mut self, samples: &[i16]) {
        self.push_rms(compute_rms_i16(samples));
    }

    pub fn poll_emit(&mut self, now: Instant) -> Option<f32> {
        let should_emit = match self.last_emit {
            None => true,
            Some(prev) => now.saturating_duration_since(prev) >= self.interval,
        };
        if !should_emit {
            return None;
        }
        self.last_emit = Some(now);
        let rms = std::mem::take(&mut self.peak_rms);
        Some(rms_to_normalized_level(rms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_to_normalized_level_maps_decibel_range() {
        assert_eq!(rms_to_normalized_level(0.0), 0.0);
        assert_eq!(rms_to_normalized_level(-0.5), 0.0);
        assert_eq!(rms_to_normalized_level(f32::NAN), 0.0);
        assert_eq!(rms_to_normalized_level(0.001), 0.0); // -60 dBFS
        assert!((rms_to_normalized_level(0.031_622_776) - 0.5).abs() < 0.01); // -30 dBFS
        assert_eq!(rms_to_normalized_level(1.0), 1.0); // 0 dBFS
        assert_eq!(rms_to_normalized_level(2.0), 1.0);
    }

    #[test]
    fn level_meter_throttles_at_25hz_and_keeps_window_peak() {
        let mut meter = LevelMeter::new(LEVEL_EMIT_INTERVAL);
        let t0 = Instant::now();

        meter.push_rms(0.1);
        meter.push_rms(0.5);
        meter.push_rms(0.2);
        let first = meter.poll_emit(t0).expect("first emit should fire");
        assert!((first - rms_to_normalized_level(0.5)).abs() < 1e-6);

        meter.push_rms(0.8);
        assert!(meter.poll_emit(t0 + Duration::from_millis(20)).is_none());
        assert!(meter.poll_emit(t0 + Duration::from_millis(39)).is_none());

        let second = meter
            .poll_emit(t0 + Duration::from_millis(40))
            .expect("emit should fire at 40ms");
        assert!((second - rms_to_normalized_level(0.8)).abs() < 1e-6);

        // 窗口重置后无新样本应回落至 0
        assert_eq!(meter.poll_emit(t0 + Duration::from_millis(80)), Some(0.0));
    }

    #[test]
    fn compute_rms_i16_handles_empty_and_constant_signal() {
        assert_eq!(compute_rms_i16(&[]), 0.0);
        assert_eq!(compute_rms_i16(&[0, 0, 0]), 0.0);
        assert!((compute_rms_i16(&[16384, -16384]) - 0.5).abs() < 1e-5);
    }
}

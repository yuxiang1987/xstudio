use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::audio::silence_filler::expected_frames_at_ns;
use crate::commands::error::{AppError, AppErrorCode};
use crate::project::storage::{
    atomic_write_bytes, MIC_AUDIO_NAME, SYS_AUDIO_NAME, WAVEFORM_FILE_NAME,
};

pub const TARGET_SAMPLE_RATE: u32 = 48_000;
const WAV_HEADER_BYTES: usize = 44;
const BITS_PER_SAMPLE: u16 = 16;
const BYTES_PER_SAMPLE: u16 = BITS_PER_SAMPLE / 8;
const ZERO_CHUNK_BYTES: [u8; 8192] = [0u8; 8192];
const WAVEFORM_CACHE_HZ: u64 = 100;

/// 48kHz 16-bit PCM 流式 WAV 写盘器，收尾时回写 RIFF / data 长度字段。
pub struct WavWriter {
    writer: BufWriter<File>,
    sample_rate: u32,
    channels: u16,
    written_frames: u64,
    finalized: bool,
}

impl WavWriter {
    pub fn create(path: &Path, sample_rate: u32, channels: u16) -> io::Result<Self> {
        let file = File::create(path)?;
        let mut writer = BufWriter::with_capacity(64 * 1024, file);
        let header = build_wav_header(sample_rate, channels, 0);
        writer.write_all(&header)?;
        Ok(Self {
            writer,
            sample_rate,
            channels,
            written_frames: 0,
            finalized: false,
        })
    }

    pub fn written_frames(&self) -> u64 {
        self.written_frames
    }

    pub fn write_samples(&mut self, samples: &[i16]) -> io::Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let channels = usize::from(self.channels.max(1));
        for &sample in samples {
            self.writer.write_all(&sample.to_le_bytes())?;
        }
        self.written_frames = self
            .written_frames
            .saturating_add((samples.len() / channels) as u64);
        Ok(())
    }

    pub fn write_zeros(&mut self, sample_count: usize) -> io::Result<()> {
        if sample_count == 0 {
            return Ok(());
        }
        let mut remaining_bytes = sample_count.saturating_mul(usize::from(BYTES_PER_SAMPLE));
        while remaining_bytes > 0 {
            let chunk = remaining_bytes.min(ZERO_CHUNK_BYTES.len());
            self.writer.write_all(&ZERO_CHUNK_BYTES[..chunk])?;
            remaining_bytes -= chunk;
        }
        let channels = usize::from(self.channels.max(1));
        self.written_frames = self
            .written_frames
            .saturating_add((sample_count / channels) as u64);
        Ok(())
    }

    /// 停录收尾时按 `RecordingClock::final_duration_ns` 对齐尾帧。
    pub fn align_tail_to_duration_ns(&mut self, duration_ns: u64) -> io::Result<u64> {
        let expected = expected_frames_at_ns(duration_ns, self.sample_rate);
        if expected <= self.written_frames {
            return Ok(0);
        }
        let missing_frames = expected - self.written_frames;
        let sample_count = (missing_frames as usize).saturating_mul(usize::from(self.channels));
        self.write_zeros(sample_count)?;
        Ok(missing_frames)
    }

    pub fn finalize(mut self) -> io::Result<()> {
        self.patch_header_and_flush()
    }

    fn patch_header_and_flush(&mut self) -> io::Result<()> {
        if self.finalized {
            return Ok(());
        }
        self.finalized = true;
        self.writer.flush()?;
        let data_bytes = self
            .written_frames
            .saturating_mul(u64::from(self.channels))
            .saturating_mul(u64::from(BYTES_PER_SAMPLE))
            .min(u64::from(u32::MAX - 36)) as u32;
        let header = build_wav_header(self.sample_rate, self.channels, data_bytes);
        let file = self.writer.get_mut();
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&header)?;
        file.flush()
    }
}

impl Drop for WavWriter {
    fn drop(&mut self) {
        let _ = self.patch_header_and_flush();
    }
}

pub fn build_wav_header(sample_rate: u32, channels: u16, data_bytes: u32) -> [u8; WAV_HEADER_BYTES] {
    let block_align = channels.saturating_mul(BYTES_PER_SAMPLE);
    let byte_rate = sample_rate.saturating_mul(u32::from(block_align));
    let riff_size = data_bytes.saturating_add(36);

    let mut header = [0u8; WAV_HEADER_BYTES];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&riff_size.to_le_bytes());
    header[8..12].copy_from_slice(b"WAVE");
    header[12..16].copy_from_slice(b"fmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    header[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM format tag
    header[22..24].copy_from_slice(&channels.to_le_bytes());
    header[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    header[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    header[32..34].copy_from_slice(&block_align.to_le_bytes());
    header[34..36].copy_from_slice(&BITS_PER_SAMPLE.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    header
}

fn read_wav_100hz_peaks(path: &Path) -> Result<Vec<f32>, AppError> {
    let file = File::open(path).map_err(|err| AppError {
        code: AppErrorCode::ProjectIoError,
        message: "无法打开音频文件提取波形".into(),
        detail: Some(format!("{}: {err}", path.display())),
    })?;
    let mut reader = BufReader::new(file);
    let mut header = [0u8; WAV_HEADER_BYTES];
    reader.read_exact(&mut header).map_err(|err| AppError {
        code: AppErrorCode::ProjectIoError,
        message: "音频 WAV 文件头无效或已损坏".into(),
        detail: Some(format!("{}: {err}", path.display())),
    })?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Err(AppError {
            code: AppErrorCode::ProjectIoError,
            message: "不支持的非 WAV 音频格式".into(),
            detail: Some(path.display().to_string()),
        });
    }

    let channels = u16::from_le_bytes([header[22], header[23]]).max(1) as usize;
    let sample_rate = u32::from_le_bytes([header[24], header[25], header[26], header[27]]).max(1);
    let frames_per_bucket = (u64::from(sample_rate) / WAVEFORM_CACHE_HZ).max(1) as usize;
    let frame_bytes = channels * usize::from(BYTES_PER_SAMPLE);

    let mut peaks = Vec::new();
    let mut chunk_buf = vec![0u8; frame_bytes * 1024];
    let mut carry = 0usize;
    let mut bucket_frame_idx = 0usize;
    let mut bucket_peak = 0.0f32;

    loop {
        let n = reader.read(&mut chunk_buf[carry..]).map_err(|err| AppError {
            code: AppErrorCode::ProjectIoError,
            message: "读取音频 WAV 数据失败".into(),
            detail: Some(format!("{}: {err}", path.display())),
        })?;
        if n == 0 {
            break;
        }
        let total = carry + n;
        let complete_bytes = total - (total % frame_bytes);
        for frame in chunk_buf[..complete_bytes].chunks_exact(frame_bytes) {
            for ch in frame.chunks_exact(2) {
                let sample = i16::from_le_bytes([ch[0], ch[1]]);
                let amp = (f32::from(sample).abs() / 32768.0).clamp(0.0, 1.0);
                if amp > bucket_peak {
                    bucket_peak = amp;
                }
            }
            bucket_frame_idx += 1;
            if bucket_frame_idx >= frames_per_bucket {
                peaks.push(bucket_peak);
                bucket_peak = 0.0;
                bucket_frame_idx = 0;
            }
        }
        carry = total - complete_bytes;
        if carry > 0 {
            chunk_buf.copy_within(complete_bytes..total, 0);
        }
    }
    if bucket_frame_idx > 0 {
        peaks.push(bucket_peak);
    }
    Ok(peaks)
}

pub fn resample_peaks(source: &[f32], bucket_count: usize) -> Vec<f32> {
    if bucket_count == 0 {
        return Vec::new();
    }
    if source.is_empty() {
        return vec![0.0; bucket_count];
    }
    let mut out = vec![0.0f32; bucket_count];
    if source.len() <= bucket_count {
        for (i, slot) in out.iter_mut().enumerate() {
            let src_idx = (i * source.len()) / bucket_count;
            *slot = source[src_idx].clamp(0.0, 1.0);
        }
        return out;
    }
    for (i, slot) in out.iter_mut().enumerate() {
        let start = (i * source.len()) / bucket_count;
        let end = (((i + 1) * source.len()) / bucket_count).max(start + 1).min(source.len());
        let mut peak = 0.0f32;
        for &v in &source[start..end] {
            if v > peak {
                peak = v;
            }
        }
        *slot = peak.clamp(0.0, 1.0);
    }
    out
}

/// 读取或首次生成 100Hz 归一化音频峰值缓存，并按 `bucket_count` 重采样返回。
pub fn load_or_generate_waveform_peaks(
    project_dir: &Path,
    bucket_count: u32,
) -> Result<Vec<f32>, AppError> {
    let target_len = bucket_count as usize;
    if target_len == 0 {
        return Ok(Vec::new());
    }

    let cache_path = project_dir.join(WAVEFORM_FILE_NAME);
    if cache_path.is_file() {
        if let Ok(raw) = std::fs::read(&cache_path) {
            if let Ok(cached) = serde_json::from_slice::<Vec<f32>>(&raw) {
                return Ok(resample_peaks(&cached, target_len));
            }
        }
    }

    let mut merged: Vec<f32> = Vec::new();
    for name in [SYS_AUDIO_NAME, MIC_AUDIO_NAME] {
        let path = project_dir.join(name);
        if path.is_file() {
            let track_peaks = read_wav_100hz_peaks(&path)?;
            if merged.len() < track_peaks.len() {
                merged.resize(track_peaks.len(), 0.0);
            }
            for (dst, src) in merged.iter_mut().zip(track_peaks.into_iter()) {
                if src > *dst {
                    *dst = src;
                }
            }
        }
    }

    if !merged.is_empty() {
        if let Ok(json_bytes) = serde_json::to_vec(&merged) {
            let _ = atomic_write_bytes(&cache_path, &json_bytes);
        }
    }

    Ok(resample_peaks(&merged, target_len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(prefix: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}-{nanos}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn wav_writer_writes_valid_header_and_aligns_tail() {
        let dir = unique_temp_dir("xstudio-wav-test");
        let path = dir.join("audio_sys.wav");

        let mut writer = WavWriter::create(&path, TARGET_SAMPLE_RATE, 2).unwrap();
        // 写入 10 帧立体声（20 个 i16）
        writer.write_samples(&[1000i16, -1000i16].repeat(10)).unwrap();
        assert_eq!(writer.written_frames(), 10);

        // 对齐到 100ms（4800 帧），应补 4790 帧
        let padded = writer.align_tail_to_duration_ns(100_000_000).unwrap();
        assert_eq!(padded, 4_790);
        assert_eq!(writer.written_frames(), 4_800);
        writer.finalize().unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let expected_data_bytes = 4_800u32 * 2 * 2;
        assert_eq!(bytes.len(), WAV_HEADER_BYTES + expected_data_bytes as usize);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            expected_data_bytes + 36
        );
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(u16::from_le_bytes(bytes[22..24].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 48_000);
        assert_eq!(
            u32::from_le_bytes(bytes[40..44].try_into().unwrap()),
            expected_data_bytes
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_waveform_peaks_generates_and_caches_envelope() {
        let dir = unique_temp_dir("xstudio-peaks-test");
        // 无音轨时返回全 0
        assert_eq!(load_or_generate_waveform_peaks(&dir, 4).unwrap(), vec![0.0; 4]);

        let mic_path = dir.join(MIC_AUDIO_NAME);
        let mut writer = WavWriter::create(&mic_path, TARGET_SAMPLE_RATE, 1).unwrap();
        // 480 帧 = 10ms（1 个 100Hz 桶）半幅值 + 480 帧静音
        writer.write_samples(&[16384i16; 480]).unwrap();
        writer.write_zeros(480).unwrap();
        writer.finalize().unwrap();

        let peaks = load_or_generate_waveform_peaks(&dir, 2).unwrap();
        assert_eq!(peaks.len(), 2);
        assert!((peaks[0] - 0.5).abs() < 0.01);
        assert_eq!(peaks[1], 0.0);
        assert!(dir.join(WAVEFORM_FILE_NAME).is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

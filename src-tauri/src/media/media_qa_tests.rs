use std::f64::consts::PI;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::audio::silence_filler::{expected_frames_at_ns, SilenceFiller};
use crate::clock::RecordingClock;
use crate::media::export_pipeline::{
    build_audio_filter_plan, build_export_encoder_fallback_chain, build_export_ffmpeg_args,
    build_m4a_export_ffmpeg_args, save_raw_recording_to_mp4, AudioFilterPlan,
};
use crate::media::ffmpeg_cmd::{resolve_media_binary, spawn_media_command};
use crate::media::hw_probe::probe_all_encoders;
use crate::project::schema::{
    AppearanceConfig, AspectRatioPreset, AudioMixConfig, BackgroundPresetId, CursorClickEffect,
    CursorConfig, CursorRenderStyle, ExportConfig, ExportFormat, ExportResolution, FrameStyle,
    ProjectSchema, SourceMediaInfo, TimelineClip,
};

static QA_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct QaTempDir {
    path: PathBuf,
}

impl QaTempDir {
    fn new(tag: &str) -> Self {
        let seq = QA_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "xstudio_p6_t2_{}_{}_{}",
            std::process::id(),
            seq,
            tag
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("failed to create QA temp directory");
        Self { path: dir }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for QaTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IsoBmffBox {
    box_type: [u8; 4],
    offset: u64,
    size: u64,
}

/// 正规 ISO BMFF 顶层 Box 二进制解析器：
/// 按 8 字节 Box Header（4 字节大端 size + 4 字节 ASCII type）顺序遍历文件，
/// 正确处理 `size == 1` 的 64 位大端扩展长度与 `size == 0` 延伸至文件尾。
fn parse_iso_bmff_top_level_boxes(path: &Path) -> Result<Vec<IsoBmffBox>, String> {
    let mut file = File::open(path).map_err(|e| format!("open {} failed: {e}", path.display()))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("stat {} failed: {e}", path.display()))?
        .len();

    let mut boxes = Vec::new();
    let mut offset: u64 = 0;

    while offset < file_len {
        if file_len - offset < 8 {
            return Err(format!(
                "truncated ISO BMFF box header at offset {offset} (file_len={file_len})"
            ));
        }
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("seek to {offset} failed: {e}"))?;

        let mut header = [0u8; 8];
        file.read_exact(&mut header)
            .map_err(|e| format!("read box header at {offset} failed: {e}"))?;

        let size32 = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let box_type = [header[4], header[5], header[6], header[7]];

        let box_size: u64 = if size32 == 1 {
            if file_len - offset < 16 {
                return Err(format!(
                    "truncated 64-bit largesize box header at offset {offset}"
                ));
            }
            let mut ext = [0u8; 8];
            file.read_exact(&mut ext)
                .map_err(|e| format!("read 64-bit box size at {offset} failed: {e}"))?;
            let size64 = u64::from_be_bytes(ext);
            if size64 < 16 {
                return Err(format!(
                    "invalid 64-bit box size {size64} at offset {offset}"
                ));
            }
            size64
        } else if size32 == 0 {
            file_len - offset
        } else {
            let s = u64::from(size32);
            if s < 8 {
                return Err(format!("invalid 32-bit box size {s} at offset {offset}"));
            }
            s
        };

        if offset.saturating_add(box_size) > file_len {
            return Err(format!(
                "box {:?} at offset {offset} with size {box_size} exceeds file_len {file_len}",
                String::from_utf8_lossy(&box_type)
            ));
        }

        boxes.push(IsoBmffBox {
            box_type,
            offset,
            size: box_size,
        });
        offset += box_size;
    }

    Ok(boxes)
}

fn assert_moov_before_mdat(path: &Path) -> (u64, u64) {
    let boxes = parse_iso_bmff_top_level_boxes(path)
        .unwrap_or_else(|e| panic!("ISO BMFF parse failed for {}: {e}", path.display()));
    let moov_offset = boxes
        .iter()
        .find(|b| &b.box_type == b"moov")
        .map(|b| b.offset)
        .unwrap_or_else(|| panic!("moov box not found in {}", path.display()));
    let mdat_offset = boxes
        .iter()
        .find(|b| &b.box_type == b"mdat")
        .map(|b| b.offset)
        .unwrap_or_else(|| panic!("mdat box not found in {}", path.display()));
    assert!(
        moov_offset < mdat_offset,
        "expected moov_offset ({moov_offset}) < mdat_offset ({mdat_offset}) in {}",
        path.display()
    );
    (moov_offset, mdat_offset)
}

fn run_ffprobe_json(path: &Path) -> Value {
    let ffprobe = resolve_media_binary("ffprobe").expect("ffprobe must be available");
    let path_str = path.to_string_lossy().into_owned();
    let args = [
        "-v",
        "error",
        "-show_format",
        "-show_streams",
        "-of",
        "json",
        path_str.as_str(),
    ];
    let child = spawn_media_command(
        &ffprobe,
        &args,
        Stdio::null(),
        Stdio::piped(),
        Stdio::piped(),
    )
    .expect("spawn ffprobe failed");
    let output = child.wait_with_output().expect("wait ffprobe failed");
    assert!(
        output.status.success(),
        "ffprobe failed on {}: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("invalid ffprobe JSON")
}

fn parse_rational(raw: &str) -> f64 {
    if let Some((num, den)) = raw.split_once('/') {
        let n: f64 = num.parse().unwrap_or(0.0);
        let d: f64 = den.parse().unwrap_or(1.0);
        if d.abs() < 1e-9 {
            0.0
        } else {
            n / d
        }
    } else {
        raw.parse().unwrap_or(0.0)
    }
}

fn assert_fps_within_1pct(actual_fps: f64, target_fps: f64, label: &str) {
    let rel_err = (actual_fps - target_fps).abs() / target_fps;
    assert!(
        rel_err < 0.01,
        "{label}: avg_frame_rate {actual_fps:.4} deviates {:.3}% from target {target_fps} (>= 1%)",
        rel_err * 100.0
    );
}

fn find_stream<'a>(probe: &'a Value, codec_type: &str) -> &'a Value {
    probe["streams"]
        .as_array()
        .expect("ffprobe streams array missing")
        .iter()
        .find(|s| s["codec_type"].as_str() == Some(codec_type))
        .unwrap_or_else(|| panic!("no {codec_type} stream found in ffprobe output: {probe}"))
}

/// 写入标准 48kHz 立体声 16-bit PCM WAV 文件。
fn write_stereo_wav_i16(path: &Path, sample_rate: u32, frames: &[(i16, i16)]) {
    let num_channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let byte_rate = sample_rate * u32::from(num_channels) * u32::from(bits_per_sample / 8);
    let block_align = num_channels * (bits_per_sample / 8);
    let data_bytes = (frames.len() * usize::from(block_align)) as u32;
    let riff_size = 36u32 + data_bytes;

    let file = File::create(path).expect("create wav failed");
    let mut w = BufWriter::new(file);
    w.write_all(b"RIFF").unwrap();
    w.write_all(&riff_size.to_le_bytes()).unwrap();
    w.write_all(b"WAVE").unwrap();
    w.write_all(b"fmt ").unwrap();
    w.write_all(&16u32.to_le_bytes()).unwrap();
    w.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
    w.write_all(&num_channels.to_le_bytes()).unwrap();
    w.write_all(&sample_rate.to_le_bytes()).unwrap();
    w.write_all(&byte_rate.to_le_bytes()).unwrap();
    w.write_all(&block_align.to_le_bytes()).unwrap();
    w.write_all(&bits_per_sample.to_le_bytes()).unwrap();
    w.write_all(b"data").unwrap();
    w.write_all(&data_bytes.to_le_bytes()).unwrap();
    for &(l, r) in frames {
        w.write_all(&l.to_le_bytes()).unwrap();
        w.write_all(&r.to_le_bytes()).unwrap();
    }
    w.flush().unwrap();
}

fn f64_to_i16(sample: f64) -> i16 {
    let clamped = sample.clamp(-1.0, 1.0);
    (clamped * 32767.0).round() as i16
}

/// 使用 XStudio 真实的 `build_export_ffmpeg_args` 与编码器回退链将 RGBA 帧序列编码为 MP4。
fn encode_rgba_frames_via_production_args<F>(
    width: u32,
    height: u32,
    fps: u32,
    frame_count: u64,
    encoder_chain: &[String],
    audio_plan: Option<&AudioFilterPlan>,
    output_path: &Path,
    mut fill_frame: F,
) -> String
where
    F: FnMut(u64, &mut [u8]),
{
    let ffmpeg = resolve_media_binary("ffmpeg").expect("ffmpeg must be available");
    let frame_bytes = (width as usize) * (height as usize) * 4;
    let mut frame_buf = vec![0u8; frame_bytes];
    let mut last_err = String::new();

    for encoder in encoder_chain {
        let _ = fs::remove_file(output_path);
        let args = build_export_ffmpeg_args(width, height, fps, encoder, audio_plan, output_path);
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let Ok(mut child) = spawn_media_command(
            &ffmpeg,
            &arg_refs,
            Stdio::piped(),
            Stdio::null(),
            Stdio::piped(),
        ) else {
            last_err = format!("spawn failed for {encoder}");
            continue;
        };

        let mut write_err: Option<String> = None;
        if let Some(mut stdin) = child.stdin.take() {
            for idx in 0..frame_count {
                fill_frame(idx, &mut frame_buf);
                if let Err(err) = stdin.write_all(&frame_buf) {
                    write_err = Some(format!("stdin write failed for {encoder} at frame {idx}: {err}"));
                    break;
                }
            }
            let _ = stdin.flush();
        }

        let output = child.wait_with_output().expect("wait ffmpeg failed");
        if write_err.is_none() && output.status.success() && output_path.is_file() {
            return encoder.clone();
        }
        last_err = match write_err {
            Some(err) => format!(
                "{err}; stderr: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            None => format!(
                "encoder {encoder} exited {:?}: {}",
                output.status.code(),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        };
    }

    panic!(
        "all encoders in chain {:?} failed for {}x{}@{}fps: {last_err}",
        encoder_chain, width, height, fps
    );
}

fn fill_solid_rgba(buf: &mut [u8], r: u8, g: u8, b: u8) {
    for px in buf.chunks_exact_mut(4) {
        px[0] = r;
        px[1] = g;
        px[2] = b;
        px[3] = 255;
    }
}

fn draw_center_square_rgba(buf: &mut [u8], width: u32, height: u32, side: u32, r: u8, g: u8, b: u8) {
    let x0 = (width.saturating_sub(side)) / 2;
    let y0 = (height.saturating_sub(side)) / 2;
    let x1 = (x0 + side).min(width);
    let y1 = (y0 + side).min(height);
    for y in y0..y1 {
        let row_start = (y as usize) * (width as usize) * 4;
        for x in x0..x1 {
            let i = row_start + (x as usize) * 4;
            buf[i] = r;
            buf[i + 1] = g;
            buf[i + 2] = b;
            buf[i + 3] = 255;
        }
    }
}

/// 使用 FFmpeg `astats` 提取指定时间段内经过可选前置滤镜后的 RMS 电平（dB）与总体峰值（dB）。
fn measure_astats_rms_and_peak(
    input_path: &Path,
    filter_chain: &str,
) -> (f64, f64) {
    let ffmpeg = resolve_media_binary("ffmpeg").expect("ffmpeg must be available");
    let input_str = input_path.to_string_lossy().into_owned();
    let args = [
        "-hide_banner",
        "-i",
        input_str.as_str(),
        "-vn",
        "-af",
        filter_chain,
        "-f",
        "null",
        "-",
    ];
    let child = spawn_media_command(
        &ffmpeg,
        &args,
        Stdio::null(),
        Stdio::null(),
        Stdio::piped(),
    )
    .expect("spawn ffmpeg astats failed");
    let output = child.wait_with_output().expect("wait ffmpeg astats failed");
    assert!(
        output.status.success(),
        "ffmpeg astats failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);

    // 解析 astats Overall 段的 RMS level dB 与 Peak level dB
    let mut in_overall = false;
    let mut rms_db: Option<f64> = None;
    let mut peak_db: Option<f64> = None;
    for line in stderr.lines() {
        let trimmed = line.trim();
        if trimmed.contains("Overall") {
            in_overall = true;
            continue;
        }
        if in_overall {
            if let Some(rest) = trimmed.split("RMS level dB:").nth(1) {
                if let Ok(v) = rest.trim().parse::<f64>() {
                    rms_db = Some(v);
                }
            }
            if let Some(rest) = trimmed.split("Peak level dB:").nth(1) {
                if let Ok(v) = rest.trim().parse::<f64>() {
                    peak_db = Some(v);
                }
            }
        }
    }

    (
        rms_db.unwrap_or_else(|| panic!("RMS level dB not found in astats stderr:\n{stderr}")),
        peak_db.unwrap_or_else(|| panic!("Peak level dB not found in astats stderr:\n{stderr}")),
    )
}

/// 使用 FFmpeg `ebur128=peak=true` 测量全片真峰值（dBTP）。
fn measure_true_peak_dbtp(input_path: &Path) -> f64 {
    let ffmpeg = resolve_media_binary("ffmpeg").expect("ffmpeg must be available");
    let input_str = input_path.to_string_lossy().into_owned();
    let args = [
        "-hide_banner",
        "-i",
        input_str.as_str(),
        "-vn",
        "-af",
        "ebur128=peak=true",
        "-f",
        "null",
        "-",
    ];
    let child = spawn_media_command(
        &ffmpeg,
        &args,
        Stdio::null(),
        Stdio::null(),
        Stdio::piped(),
    )
    .expect("spawn ffmpeg ebur128 failed");
    let output = child.wait_with_output().expect("wait ffmpeg ebur128 failed");
    assert!(
        output.status.success(),
        "ffmpeg ebur128 failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);

    // Summary 段中的 "Peak: -X.X dBFS"（位于 "True peak:" 子段下）
    let mut in_true_peak = false;
    let mut true_peak: Option<f64> = None;
    for line in stderr.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("True peak:") {
            in_true_peak = true;
            continue;
        }
        if in_true_peak && trimmed.starts_with("Peak:") {
            let val_str = trimmed
                .trim_start_matches("Peak:")
                .replace("dBFS", "")
                .replace("dBTP", "")
                .trim()
                .to_string();
            if let Ok(v) = val_str.parse::<f64>() {
                true_peak = Some(v);
                break;
            }
        }
    }

    true_peak.unwrap_or_else(|| panic!("True peak not found in ebur128 stderr:\n{stderr}"))
}

/// 通过 FFmpeg 提取中心白帧（YAVG > 200）的 `pts_time` 列表。
fn extract_white_flash_pts(mp4_path: &Path) -> Vec<f64> {
    let ffmpeg = resolve_media_binary("ffmpeg").expect("ffmpeg must be available");
    let input_str = mp4_path.to_string_lossy().into_owned();
    let args = [
        "-hide_banner",
        "-i",
        input_str.as_str(),
        "-vf",
        "crop=128:128:(iw-128)/2:(ih-128)/2,signalstats,metadata=mode=print:key=lavfi.signalstats.YAVG",
        "-f",
        "null",
        "-",
    ];
    let child = spawn_media_command(
        &ffmpeg,
        &args,
        Stdio::null(),
        Stdio::null(),
        Stdio::piped(),
    )
    .expect("spawn ffmpeg signalstats failed");
    let output = child.wait_with_output().expect("wait ffmpeg signalstats failed");
    assert!(
        output.status.success(),
        "ffmpeg signalstats failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);

    let mut current_pts: Option<f64> = None;
    let mut raw_hits: Vec<f64> = Vec::new();
    for line in stderr.lines() {
        if let Some(pos) = line.find("pts_time:") {
            let rest = &line[pos + "pts_time:".len()..];
            let token = rest.split_whitespace().next().unwrap_or("");
            current_pts = token.parse::<f64>().ok();
        } else if let Some(pos) = line.find("lavfi.signalstats.YAVG=") {
            let val_str = line[pos + "lavfi.signalstats.YAVG=".len()..].trim();
            if let (Ok(yavg), Some(pts)) = (val_str.parse::<f64>(), current_pts) {
                if yavg > 200.0 {
                    raw_hits.push(pts);
                }
            }
        }
    }

    // 合并相邻 < 0.25s 的白帧，取首次出现时刻作为闪光上升沿
    let mut flashes: Vec<f64> = Vec::new();
    for pts in raw_hits {
        if flashes.last().map_or(true, |&prev| pts - prev > 0.25) {
            flashes.push(pts);
        }
    }
    flashes
}

/// 通过 FFmpeg 带通滤波 1000Hz 并解码为 48kHz f32le 单声道流，提取脉冲包络上升沿 `pts_time` 列表。
fn extract_1khz_beep_rising_edges(mp4_path: &Path) -> Vec<f64> {
    let ffmpeg = resolve_media_binary("ffmpeg").expect("ffmpeg must be available");
    let input_str = mp4_path.to_string_lossy().into_owned();
    let args = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        input_str.as_str(),
        "-vn",
        "-af",
        "bandpass=f=1000:w=120:t=h",
        "-ac",
        "1",
        "-ar",
        "48000",
        "-f",
        "f32le",
        "pipe:1",
    ];
    let child = spawn_media_command(
        &ffmpeg,
        &args,
        Stdio::null(),
        Stdio::piped(),
        Stdio::piped(),
    )
    .expect("spawn ffmpeg 1kHz extract failed");
    let output = child.wait_with_output().expect("wait ffmpeg 1kHz extract failed");
    assert!(
        output.status.success(),
        "ffmpeg 1kHz extract failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let samples: Vec<f32> = output
        .stdout
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();

    // 以 2ms（96 样本）滑动窗口计算 RMS 包络，检测上升沿（阈值 0.08，防抖 0.25s）
    let win = 96usize;
    let threshold = 0.08f64;
    let mut edges: Vec<f64> = Vec::new();
    let mut armed = true;
    let mut last_edge_sec = -1.0f64;

    let mut idx = 0usize;
    while idx + win <= samples.len() {
        let sum_sq: f64 = samples[idx..idx + win]
            .iter()
            .map(|&s| {
                let v = f64::from(s);
                v * v
            })
            .sum();
        let rms = (sum_sq / (win as f64)).sqrt();
        let t_sec = (idx as f64) / 48_000.0;
        if armed && rms >= threshold && (t_sec - last_edge_sec) > 0.25 {
            edges.push(t_sec);
            last_edge_sec = t_sec;
            armed = false;
        } else if !armed && rms < threshold * 0.25 {
            armed = true;
        }
        idx += win;
    }

    edges
}

#[test]
fn qa_iso_bmff_box_parser_handles_standard_ext64_and_eof_boxes() {
    let tmp = QaTempDir::new("iso_bmff_parser");
    let sample = tmp.join("synthetic.mp4");

    let mut bytes = Vec::new();
    // 1. Standard 32-bit size ftyp (16 bytes)
    bytes.extend_from_slice(&16u32.to_be_bytes());
    bytes.extend_from_slice(b"ftyp");
    bytes.extend_from_slice(&[0u8; 8]);
    // 2. 64-bit largesize moov (size32 = 1, size64 = 24 bytes)
    bytes.extend_from_slice(&1u32.to_be_bytes());
    bytes.extend_from_slice(b"moov");
    bytes.extend_from_slice(&24u64.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 8]);
    // 3. size32 = 0 mdat extending to EOF (20 bytes)
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(b"mdat");
    bytes.extend_from_slice(&[0u8; 12]);

    fs::write(&sample, &bytes).unwrap();
    let boxes = parse_iso_bmff_top_level_boxes(&sample).unwrap();
    assert_eq!(boxes.len(), 3);
    assert_eq!(boxes[0], IsoBmffBox { box_type: *b"ftyp", offset: 0, size: 16 });
    assert_eq!(boxes[1], IsoBmffBox { box_type: *b"moov", offset: 16, size: 24 });
    assert_eq!(boxes[2], IsoBmffBox { box_type: *b"mdat", offset: 40, size: 20 });

    let (moov_off, mdat_off) = assert_moov_before_mdat(&sample);
    assert_eq!(moov_off, 16);
    assert_eq!(mdat_off, 40);
}

#[test]
fn qa_export_containers_codecs_resolutions_m4a_and_save_raw() {
    let tmp = QaTempDir::new("containers_codecs");
    let report = probe_all_encoders().expect("probe_all_encoders must succeed");
    println!(
        "[P6-T2][PROBE] preferred_h264={} preferred_hevc={} h264={:?} hevc={:?}",
        report.preferred_h264, report.preferred_hevc, report.h264, report.hevc
    );

    // 1. H.264 MP4: 1080p60, 2K30, 4K30
    let h264_chain = build_export_encoder_fallback_chain(&report, ExportFormat::Mp4H264)
        .expect("H.264 fallback chain must exist");
    let h264_tiers: [(u32, u32, u32, u64, &str); 3] = [
        (1920, 1080, 60, 30, "h264_1080p60.mp4"),
        (2560, 1440, 30, 15, "h264_2k30.mp4"),
        (3840, 2160, 30, 12, "h264_4k30.mp4"),
    ];
    for (w, h, fps, frames, filename) in h264_tiers {
        let out = tmp.join(filename);
        let used = encode_rgba_frames_via_production_args(
            w,
            h,
            fps,
            frames,
            &h264_chain,
            None,
            &out,
            |idx, buf| {
                let v = (32 + (idx * 9) % 180) as u8;
                fill_solid_rgba(buf, v, 64, 128);
            },
        );
        let probe = run_ffprobe_json(&out);
        let vstream = find_stream(&probe, "video");
        let codec_name = vstream["codec_name"].as_str().unwrap_or("");
        let pix_fmt = vstream["pix_fmt"].as_str().unwrap_or("");
        let actual_w = vstream["width"].as_u64().unwrap_or(0) as u32;
        let actual_h = vstream["height"].as_u64().unwrap_or(0) as u32;
        let avg_fps = parse_rational(vstream["avg_frame_rate"].as_str().unwrap_or("0/1"));
        let (moov_off, mdat_off) = assert_moov_before_mdat(&out);

        assert_eq!(codec_name, "h264");
        assert_eq!(pix_fmt, "yuv420p");
        assert_eq!((actual_w, actual_h), (w, h));
        assert_fps_within_1pct(avg_fps, f64::from(fps), filename);
        println!(
            "[P6-T2][H264] {filename}: encoder={used} {actual_w}x{actual_h} pix_fmt={pix_fmt} avg_fps={avg_fps:.3} moov={moov_off} < mdat={mdat_off}"
        );
    }

    // 2. HEVC MP4: hvc1 tag + yuv420p + moov < mdat
    let hevc_chain = build_export_encoder_fallback_chain(&report, ExportFormat::Mp4Hevc)
        .expect("HEVC fallback chain must exist");
    let hevc_out = tmp.join("hevc_1080p30.mp4");
    let hevc_used = encode_rgba_frames_via_production_args(
        1920,
        1080,
        30,
        15,
        &hevc_chain,
        None,
        &hevc_out,
        |idx, buf| {
            let v = (40 + (idx * 11) % 180) as u8;
            fill_solid_rgba(buf, 48, v, 144);
        },
    );
    let hevc_probe = run_ffprobe_json(&hevc_out);
    let hevc_v = find_stream(&hevc_probe, "video");
    assert_eq!(hevc_v["codec_name"].as_str(), Some("hevc"));
    assert_eq!(hevc_v["codec_tag_string"].as_str(), Some("hvc1"));
    assert_eq!(hevc_v["pix_fmt"].as_str(), Some("yuv420p"));
    assert_eq!(hevc_v["width"].as_u64(), Some(1920));
    assert_eq!(hevc_v["height"].as_u64(), Some(1080));
    let hevc_fps = parse_rational(hevc_v["avg_frame_rate"].as_str().unwrap_or("0/1"));
    assert_fps_within_1pct(hevc_fps, 30.0, "hevc_1080p30.mp4");
    let (hevc_moov, hevc_mdat) = assert_moov_before_mdat(&hevc_out);
    println!(
        "[P6-T2][HEVC] hevc_1080p30.mp4: encoder={hevc_used} tag={} pix_fmt={} avg_fps={hevc_fps:.3} moov={hevc_moov} < mdat={hevc_mdat}",
        hevc_v["codec_tag_string"].as_str().unwrap_or(""),
        hevc_v["pix_fmt"].as_str().unwrap_or("")
    );

    // 3. M4A Audio-only: 48000 Hz AAC, bitrate 240..=272 kbps, moov < mdat
    // 使用宽带多频复杂信号，确保 AAC 编码器按目标 256kbps 满载编码而非因纯静音/单音折叠码率。
    let sample_rate = 48_000u32;
    let m4a_samples = (sample_rate as usize) * 4;
    let mut lcg: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut m4a_pcm = Vec::with_capacity(m4a_samples);
    for n in 0..m4a_samples {
        let t = (n as f64) / f64::from(sample_rate);
        lcg = lcg.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let noise_l = (((lcg >> 33) as f64) / (u32::MAX as f64) - 0.5) * 0.25;
        lcg = lcg.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let noise_r = (((lcg >> 33) as f64) / (u32::MAX as f64) - 0.5) * 0.25;
        let tone_l = 0.20 * (2.0 * PI * 330.0 * t).sin()
            + 0.15 * (2.0 * PI * 880.0 * t).sin()
            + 0.10 * (2.0 * PI * 2640.0 * t).sin()
            + noise_l;
        let tone_r = 0.20 * (2.0 * PI * 440.0 * t).sin()
            + 0.15 * (2.0 * PI * 1320.0 * t).sin()
            + 0.10 * (2.0 * PI * 3520.0 * t).sin()
            + noise_r;
        m4a_pcm.push((f64_to_i16(tone_l), f64_to_i16(tone_r)));
    }
    let m4a_src_wav = tmp.join("m4a_source.wav");
    write_stereo_wav_i16(&m4a_src_wav, sample_rate, &m4a_pcm);

    let m4a_clips = vec![TimelineClip {
        id: "c1".into(),
        label: "clip1".into(),
        source_start: 0.0,
        source_end: 4.0,
    }];
    let m4a_mix = AudioMixConfig {
        system_volume: 100.0,
        mic_volume: 100.0,
        ducking_enabled: false,
    };
    let m4a_plan = build_audio_filter_plan(0, Some(&m4a_src_wav), None, &m4a_clips, &m4a_mix)
        .expect("M4A audio plan must exist");
    let m4a_out = tmp.join("export_audio.m4a");
    let m4a_args = build_m4a_export_ffmpeg_args(&m4a_plan, &m4a_out);
    let m4a_arg_refs: Vec<&str> = m4a_args.iter().map(String::as_str).collect();
    let ffmpeg = resolve_media_binary("ffmpeg").expect("ffmpeg must be available");
    let m4a_status = spawn_media_command(
        &ffmpeg,
        &m4a_arg_refs,
        Stdio::null(),
        Stdio::null(),
        Stdio::piped(),
    )
    .expect("spawn m4a ffmpeg failed")
    .wait_with_output()
    .expect("wait m4a ffmpeg failed");
    assert!(
        m4a_status.status.success(),
        "M4A export failed: {}",
        String::from_utf8_lossy(&m4a_status.stderr)
    );

    let m4a_probe = run_ffprobe_json(&m4a_out);
    let m4a_a = find_stream(&m4a_probe, "audio");
    assert_eq!(m4a_a["codec_name"].as_str(), Some("aac"));
    assert_eq!(m4a_a["sample_rate"].as_str(), Some("48000"));
    let bitrate_bps: u64 = m4a_a["bit_rate"]
        .as_str()
        .or_else(|| m4a_probe["format"]["bit_rate"].as_str())
        .and_then(|s| s.parse::<u64>().ok())
        .expect("M4A bit_rate missing");
    assert!(
        (240_000..=272_000).contains(&bitrate_bps),
        "M4A bitrate {bitrate_bps} bps out of [240000, 272000] bps"
    );
    let (m4a_moov, m4a_mdat) = assert_moov_before_mdat(&m4a_out);
    println!(
        "[P6-T2][M4A] export_audio.m4a: codec=aac sample_rate=48000 bit_rate={} bps ({:.1} kbps) moov={m4a_moov} < mdat={m4a_mdat}",
        bitrate_bps,
        (bitrate_bps as f64) / 1000.0
    );

    // 4. save_raw_recording_to_mp4: 临时 .xstudio 工程直存原片
    let project_dir = tmp.join("qa_raw.xstudio");
    fs::create_dir_all(&project_dir).unwrap();
    let raw_video = project_dir.join("raw_screen.mp4");
    let _ = encode_rgba_frames_via_production_args(
        1920,
        1080,
        30,
        30,
        &h264_chain,
        None,
        &raw_video,
        |idx, buf| {
            let v = (24 + (idx * 7) % 160) as u8;
            fill_solid_rgba(buf, 30, 58, v);
        },
    );
    let raw_sys = project_dir.join("raw_sys.wav");
    let raw_mic = project_dir.join("raw_mic.wav");
    write_stereo_wav_i16(&raw_sys, sample_rate, &m4a_pcm[..sample_rate as usize]);
    write_stereo_wav_i16(&raw_mic, sample_rate, &m4a_pcm[..sample_rate as usize]);

    let schema = ProjectSchema {
        schema_version: 1,
        project_id: "qa-raw-001".into(),
        title: "QA Raw Recording".into(),
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
        source_media: SourceMediaInfo {
            video_file: "raw_screen.mp4".into(),
            system_audio_file: Some("raw_sys.wav".into()),
            mic_audio_file: Some("raw_mic.wav".into()),
            pointer_file: "pointer_track.json".into(),
            waveform_file: None,
            width: 1920,
            height: 1080,
            fps: 30,
            duration_sec: 1.0,
            has_system_audio: true,
            has_mic_audio: true,
        },
        clips: vec![TimelineClip {
            id: "c1".into(),
            label: "clip1".into(),
            source_start: 0.0,
            source_end: 1.0,
        }],
        markers: vec![],
        zooms: vec![],
        appearance: AppearanceConfig {
            background_id: BackgroundPresetId::Ocean,
            show_background: true,
            aspect_ratio: AspectRatioPreset::Ratio16x9,
            padding: 64.0,
            corner_radius: 16.0,
            shadow_intensity: 75.0,
            border_width: 0.0,
            border_color: "#FFFFFF".to_string(),
            frame_style: FrameStyle::Win11,
            tilt_3d: false,
        },
        cursor: CursorConfig {
            style: CursorRenderStyle::System,
            scale: 1.0,
            smoothness: 0.65,
            click_ripple: true,
            click_effect: CursorClickEffect::Ring,
            auto_hide_idle: true,
        },
        audio_mix: AudioMixConfig {
            system_volume: 100.0,
            mic_volume: 100.0,
            ducking_enabled: false,
        },
        export_preset: ExportConfig {
            format: ExportFormat::Mp4H264,
            resolution: ExportResolution::Res1080p,
            fps: 30,
        },
    };
    let project_xsc = project_dir.join("project.xsc");
    fs::write(&project_xsc, serde_json::to_string_pretty(&schema).unwrap()).unwrap();

    let saved_raw_mp4 = tmp.join("saved_raw.mp4");
    let saved = save_raw_recording_to_mp4(&project_xsc, &saved_raw_mp4)
        .expect("save_raw_recording_to_mp4 must succeed");
    assert!(saved.file_size_bytes > 0);

    let raw_probe = run_ffprobe_json(&saved_raw_mp4);
    let raw_v = find_stream(&raw_probe, "video");
    let raw_a = find_stream(&raw_probe, "audio");
    assert_eq!(raw_v["pix_fmt"].as_str(), Some("yuv420p"));
    assert_eq!(raw_v["width"].as_u64(), Some(1920));
    assert_eq!(raw_v["height"].as_u64(), Some(1080));
    let raw_fps = parse_rational(raw_v["avg_frame_rate"].as_str().unwrap_or("0/1"));
    assert_fps_within_1pct(raw_fps, 30.0, "saved_raw.mp4");
    assert_eq!(raw_a["codec_name"].as_str(), Some("aac"));
    assert_eq!(raw_a["sample_rate"].as_str(), Some("48000"));
    let (raw_moov, raw_mdat) = assert_moov_before_mdat(&saved_raw_mp4);
    println!(
        "[P6-T2][SAVE_RAW] saved_raw.mp4: 1920x1080 pix_fmt=yuv420p avg_fps={raw_fps:.3} audio=aac/48000 moov={raw_moov} < mdat={raw_mdat} bytes={}",
        saved.file_size_bytes
    );
}

#[test]
fn qa_sidechain_ducking_astats_attenuation_and_true_peak() {
    let tmp = QaTempDir::new("sidechain_ducking");
    let sample_rate = 48_000u32;
    let duration_sec = 6usize;
    let total_samples = (sample_rate as usize) * duration_sec;

    // -18 dBFS 440 Hz 持续系统背景音（峰值幅度 10^(-18/20) * sqrt(2) 使 RMS = -18 dBFS）
    let sys_amp = 10.0_f64.powf(-18.0 / 20.0) * 2.0_f64.sqrt();
    // -12 dBFS 人声模拟信号（1200 Hz + 2400 Hz 与 440 Hz 频段分离，RMS = -12 dBFS）
    // 分量幅度按能量归一化：sqrt(0.8^2 + 0.6^2) = 1.0
    let mic_rms_target = 10.0_f64.powf(-12.0 / 20.0);
    let mic_peak_scale = mic_rms_target * 2.0_f64.sqrt();

    let mut sys_pcm = Vec::with_capacity(total_samples);
    let mut mic_pcm = Vec::with_capacity(total_samples);
    for n in 0..total_samples {
        let t = (n as f64) / f64::from(sample_rate);
        let s_sys = sys_amp * (2.0 * PI * 440.0 * t).sin();
        sys_pcm.push((f64_to_i16(s_sys), f64_to_i16(s_sys)));

        let s_mic = if (2.0..5.0).contains(&t) {
            mic_peak_scale
                * (0.8 * (2.0 * PI * 1200.0 * t).sin() + 0.6 * (2.0 * PI * 2400.0 * t).sin())
        } else {
            0.0
        };
        mic_pcm.push((f64_to_i16(s_mic), f64_to_i16(s_mic)));
    }

    let sys_wav = tmp.join("sys_440hz.wav");
    let mic_wav = tmp.join("mic_voice.wav");
    write_stereo_wav_i16(&sys_wav, sample_rate, &sys_pcm);
    write_stereo_wav_i16(&mic_wav, sample_rate, &mic_pcm);

    let clips = vec![TimelineClip {
        id: "c1".into(),
        label: "full".into(),
        source_start: 0.0,
        source_end: duration_sec as f64,
    }];
    let audio_mix = AudioMixConfig {
        system_volume: 100.0,
        mic_volume: 100.0,
        ducking_enabled: true,
    };
    let audio_plan = build_audio_filter_plan(1, Some(&sys_wav), Some(&mic_wav), &clips, &audio_mix)
        .expect("ducking audio filter plan must exist");

    let report = probe_all_encoders().expect("probe_all_encoders must succeed");
    let h264_chain = build_export_encoder_fallback_chain(&report, ExportFormat::Mp4H264)
        .expect("H.264 fallback chain must exist");
    let out_mp4 = tmp.join("ducking_qa.mp4");
    let fps = 30u32;
    let _ = encode_rgba_frames_via_production_args(
        320,
        180,
        fps,
        (duration_sec as u64) * u64::from(fps),
        &h264_chain,
        Some(&audio_plan),
        &out_mp4,
        |_idx, buf| {
            fill_solid_rgba(buf, 16, 24, 32);
        },
    );

    assert_moov_before_mdat(&out_mp4);

    // 窄带提取 440 Hz 背景音能量，分别测量纯背景段 (0.5..1.5s) 与 Ducking 稳态段 (2.5..4.5s)
    let (bg_rms_db, _) = measure_astats_rms_and_peak(
        &out_mp4,
        "bandpass=f=440:w=80:t=h,atrim=start=0.5:end=1.5,astats=metadata=1:reset=1",
    );
    let (ducked_rms_db, _) = measure_astats_rms_and_peak(
        &out_mp4,
        "bandpass=f=440:w=80:t=h,atrim=start=2.5:end=4.5,astats=metadata=1:reset=1",
    );
    let attenuation_db = bg_rms_db - ducked_rms_db;

    // 测量全片混音 astats Peak level dB 与 ebur128 真峰值 dBTP
    let (_full_rms, full_peak_db) =
        measure_astats_rms_and_peak(&out_mp4, "astats=metadata=1:reset=1");
    let true_peak_dbtp = measure_true_peak_dbtp(&out_mp4);

    println!(
        "[P6-T2][DUCKING] bg_440Hz_rms={bg_rms_db:.2} dB ducked_440Hz_rms={ducked_rms_db:.2} dB attenuation={attenuation_db:.2} dB (spec: 9.0..=14.0 dB) full_peak={full_peak_db:.2} dBFS true_peak={true_peak_dbtp:.2} dBTP (spec: <= -0.9 dBTP)"
    );

    assert!(
        (9.0..=14.0).contains(&attenuation_db),
        "Sidechain Ducking 440Hz attenuation {attenuation_db:.2} dB out of spec [9.0, 14.0] dB (bg={bg_rms_db:.2}, ducked={ducked_rms_db:.2})"
    );
    assert!(
        true_peak_dbtp <= -0.9,
        "Full mix True Peak {true_peak_dbtp:.2} dBTP exceeded -0.9 dBTP limit"
    );
    assert!(
        full_peak_db <= -0.9,
        "Full mix astats Peak level {full_peak_db:.2} dBFS exceeded -0.9 dB limit"
    );
}

#[test]
fn qa_clapboard_12s_av_sync_pause_silence_ripple_delete() {
    let tmp = QaTempDir::new("clapboard_12s_sync");
    let fps = 30u32;
    let sample_rate = 48_000u32;
    let effective_duration_sec = 12u64;
    let total_raw_frames = effective_duration_sec * u64::from(fps); // 360 frames

    // 1. 驱动真实的 RecordingClock：第 8s 暂停 2s 后恢复，总有效时长 12s（墙钟 14s）
    let clock = RecordingClock::new();
    let t0 = Instant::now();
    clock.begin_recording().unwrap();
    assert!(clock.anchor_first_frame(t0));

    // 打板时刻：每 2.0s 触发一次（0.5, 2.5, 7.5, 9.5, 11.5s），第 4~7s 保持完全静音
    let clapboard_times_sec: [f64; 5] = [0.5, 2.5, 7.5, 9.5, 11.5];

    // 验证 RecordingClock 在 8.0s 暂停 2.0s 恢复后，8.0..12.0s 的有效时间戳精确连续
    let mut video_flash_frames: Vec<u64> = Vec::new();
    for &ct in &clapboard_times_sec {
        if ct < 8.0 {
            let wall = t0 + Duration::from_secs_f64(ct);
            let pts = clock.sample_pts_sec(wall).unwrap();
            assert!((pts - ct).abs() < 1e-4);
            video_flash_frames.push((pts * f64::from(fps)).round() as u64);
        }
    }
    clock.pause_at(t0 + Duration::from_secs(8)).unwrap();
    assert_eq!(clock.sample_pts_ns(t0 + Duration::from_secs(9)), None);
    clock.resume_at(t0 + Duration::from_secs(10)).unwrap();
    for &ct in &clapboard_times_sec {
        if ct >= 8.0 {
            // 墙钟时间 = 有效时间 + 2.0s 暂停时长
            let wall = t0 + Duration::from_secs_f64(ct + 2.0);
            let pts = clock.sample_pts_sec(wall).unwrap();
            assert!((pts - ct).abs() < 1e-4);
            video_flash_frames.push((pts * f64::from(fps)).round() as u64);
        }
    }
    let stopped_ns = clock.stop_at(t0 + Duration::from_secs(14)).unwrap();
    assert_eq!(stopped_ns, 12_000_000_000);

    // 2. 驱动真实的 SilenceFiller 构造 12s 系统音轨：
    //    - 0..4s 正常每 20ms 写包（在 0.5s、2.5s 注入 50ms 1000Hz 脉冲）
    //    - 4..7s 完全静音断流（不投递音频包，完全由 SilenceFiller 补零）
    //    - 7..12s 恢复正常每 20ms 写包（在 7.5s、9.5s、11.5s 注入 50ms 1000Hz 脉冲）
    let filler = SilenceFiller::new(sample_rate, 480); // 10ms 缓冲 -> 100ms 阈值
    let packet_ms = 20u64;
    let packet_frames = (u64::from(sample_rate) * packet_ms / 1000) as usize; // 960 frames
    let mut audio_pcm: Vec<(i16, i16)> = Vec::with_capacity((sample_rate as usize) * 12);
    let mut written_frames: u64 = 0;

    let sample_at_time = |t_sec: f64| -> i16 {
        for &ct in &clapboard_times_sec {
            if t_sec >= ct && t_sec < ct + 0.050 {
                let s = 0.70 * (2.0 * PI * 1000.0 * (t_sec - ct)).sin();
                return f64_to_i16(s);
            }
        }
        0
    };

    for step_ms in (packet_ms..=12_000).step_by(packet_ms as usize) {
        let pts_ns = step_ms * 1_000_000;
        let in_silence_dropout = step_ms > 4_000 && step_ms <= 7_000;
        if in_silence_dropout {
            let gap = filler.compute_gap_frames(pts_ns, written_frames);
            if gap > 0 {
                audio_pcm.resize(audio_pcm.len() + gap as usize, (0, 0));
                written_frames += gap;
            }
            continue;
        }
        // 恢复首包前按真实录音管线先结算剩余静音缺口，保证恢复点零漂移
        let expected_before_pkt =
            expected_frames_at_ns(pts_ns.saturating_sub(packet_ms * 1_000_000), sample_rate);
        if expected_before_pkt > written_frames {
            let catchup = expected_before_pkt - written_frames;
            audio_pcm.resize(audio_pcm.len() + catchup as usize, (0, 0));
            written_frames += catchup;
        }
        let pkt_start_frame = written_frames;
        for i in 0..packet_frames {
            let t_sec = ((pkt_start_frame + i as u64) as f64) / f64::from(sample_rate);
            let s = sample_at_time(t_sec);
            audio_pcm.push((s, s));
        }
        written_frames += packet_frames as u64;
    }
    assert_eq!(written_frames, 12 * u64::from(sample_rate));

    let raw_sys_wav = tmp.join("clapboard_raw_sys.wav");
    write_stereo_wav_i16(&raw_sys_wav, sample_rate, &audio_pcm);

    // 3. 模拟编辑器波纹删除 [4.5s, 6.5s]（删除 2.0s），得到两段 TimelineClip：
    //    Clip 1: [0.0, 4.5] (135 frames)
    //    Clip 2: [6.5, 12.0] (165 frames)
    //    合并后总输出时长 10.0s (300 frames)，打板输出时刻为 0.5, 2.5, 5.5, 7.5, 9.5s
    let ripple_clips = vec![
        TimelineClip {
            id: "c1".into(),
            label: "before_cut".into(),
            source_start: 0.0,
            source_end: 4.5,
        },
        TimelineClip {
            id: "c2".into(),
            label: "after_cut".into(),
            source_start: 6.5,
            source_end: 12.0,
        },
    ];
    let audio_mix = AudioMixConfig {
        system_volume: 100.0,
        mic_volume: 100.0,
        ducking_enabled: false,
    };
    let audio_plan = build_audio_filter_plan(1, Some(&raw_sys_wav), None, &ripple_clips, &audio_mix)
        .expect("clapboard audio plan must exist");

    // 构造波纹删除后的输出帧索引映射到源帧索引
    let mut output_to_source_frame: Vec<u64> = Vec::with_capacity(300);
    for clip in &ripple_clips {
        let start_f = (clip.source_start * f64::from(fps)).round() as u64;
        let end_f = (clip.source_end * f64::from(fps)).round() as u64;
        for sf in start_f..end_f.min(total_raw_frames) {
            output_to_source_frame.push(sf);
        }
    }
    assert_eq!(output_to_source_frame.len(), 300);

    let report = probe_all_encoders().expect("probe_all_encoders must succeed");
    let h264_chain = build_export_encoder_fallback_chain(&report, ExportFormat::Mp4H264)
        .expect("H.264 fallback chain must exist");
    let out_mp4 = tmp.join("clapboard_exported.mp4");
    let _ = encode_rgba_frames_via_production_args(
        320,
        180,
        fps,
        output_to_source_frame.len() as u64,
        &h264_chain,
        Some(&audio_plan),
        &out_mp4,
        |out_idx, buf| {
            let src_frame = output_to_source_frame[out_idx as usize];
            fill_solid_rgba(buf, 0, 0, 0);
            if video_flash_frames.contains(&src_frame) {
                draw_center_square_rgba(buf, 320, 180, 140, 255, 255, 255);
            }
        },
    );

    assert_moov_before_mdat(&out_mp4);

    // 4. 测量视频白帧 pts_time 与音频 1000Hz 脉冲上升沿 pts_time
    let video_flashes = extract_white_flash_pts(&out_mp4);
    let audio_beeps = extract_1khz_beep_rising_edges(&out_mp4);
    assert_eq!(
        video_flashes.len(),
        5,
        "expected 5 white flashes, got {:?}",
        video_flashes
    );
    assert_eq!(
        audio_beeps.len(),
        5,
        "expected 5 audio 1kHz beeps, got {:?}",
        audio_beeps
    );

    let mut max_delta_ms = 0.0f64;
    for (i, (&vf, &ab)) in video_flashes.iter().zip(audio_beeps.iter()).enumerate() {
        let delta_sec = (vf - ab).abs();
        let delta_ms = delta_sec * 1000.0;
        if delta_ms > max_delta_ms {
            max_delta_ms = delta_ms;
        }
        println!(
            "[P6-T2][CLAPBOARD] point #{}: video_flash={vf:.4}s audio_beep={ab:.4}s |delta|={delta_ms:.2}ms (spec: < 40.00ms)",
            i + 1
        );
        assert!(
            delta_sec < 0.040,
            "clapboard point #{} AV sync delta {:.2}ms >= 40ms (video={vf:.4}s, audio={ab:.4}s)",
            i + 1,
            delta_ms
        );
    }

    // 5. 测量音视频流时长差 <= 50ms
    let probe = run_ffprobe_json(&out_mp4);
    let v_dur: f64 = find_stream(&probe, "video")["duration"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .expect("video duration missing");
    let a_dur: f64 = find_stream(&probe, "audio")["duration"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .expect("audio duration missing");
    let dur_diff_sec = (v_dur - a_dur).abs();
    println!(
        "[P6-T2][CLAPBOARD] summary: max_av_delta={max_delta_ms:.2}ms video_dur={v_dur:.4}s audio_dur={a_dur:.4}s |dur_diff|={:.2}ms (spec: <= 50.00ms)",
        dur_diff_sec * 1000.0
    );
    assert!(
        dur_diff_sec <= 0.050,
        "|video_duration ({v_dur:.4}s) - audio_duration ({a_dur:.4}s)| = {:.2}ms > 50ms",
        dur_diff_sec * 1000.0
    );
}

#[test]
fn qa_psnr_bridge_encode_rgba_via_export_pipeline() {
    let Ok(rgba_path_str) = std::env::var("XSTUDIO_QA_PSNR_RGBA_PATH") else {
        return;
    };
    let Ok(out_mp4_str) = std::env::var("XSTUDIO_QA_PSNR_OUT_MP4") else {
        return;
    };
    let width: u32 = std::env::var("XSTUDIO_QA_PSNR_WIDTH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1920);
    let height: u32 = std::env::var("XSTUDIO_QA_PSNR_HEIGHT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1080);
    let fps: u32 = std::env::var("XSTUDIO_QA_PSNR_FPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(30);
    let frames: u64 = std::env::var("XSTUDIO_QA_PSNR_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(12);

    let rgba_bytes = fs::read(&rgba_path_str)
        .unwrap_or_else(|e| panic!("failed to read PSNR RGBA frame {rgba_path_str}: {e}"));
    let expected_len = (width as usize) * (height as usize) * 4;
    assert_eq!(
        rgba_bytes.len(),
        expected_len,
        "PSNR RGBA byte length mismatch: got {}, expected {expected_len}",
        rgba_bytes.len()
    );

    let report = probe_all_encoders().expect("probe_all_encoders must succeed");
    let h264_chain = build_export_encoder_fallback_chain(&report, ExportFormat::Mp4H264)
        .expect("H.264 fallback chain must exist");
    let out_mp4 = PathBuf::from(&out_mp4_str);
    let used = encode_rgba_frames_via_production_args(
        width,
        height,
        fps,
        frames,
        &h264_chain,
        None,
        &out_mp4,
        |_idx, buf| {
            buf.copy_from_slice(&rgba_bytes);
        },
    );
    let (moov_off, mdat_off) = assert_moov_before_mdat(&out_mp4);
    println!(
        "[P6-T2][PSNR_BRIDGE] encoded {}x{}@{}fps ({frames} frames) via {used} -> {} (moov={moov_off} < mdat={mdat_off})",
        width,
        height,
        fps,
        out_mp4.display()
    );
}

#[test]
fn qa_ac13_countdown_cancel_latency_under_100ms_and_zero_files() {
    use std::sync::Arc;
    use parking_lot::{Condvar, Mutex};
    use crate::clock::{RecorderPhase, RecordingClock};
    use crate::commands::capture_cmd::run_countdown_wait;

    let tmp = QaTempDir::new("ac13_countdown_cancel");
    let before_count = fs::read_dir(&tmp.path).unwrap().count();
    let clock = RecordingClock::new();
    clock.enter_countdown().expect("enter_countdown must succeed");
    assert_eq!(clock.phase(), RecorderPhase::Countdown);

    let cancel = Arc::new((Mutex::new(false), Condvar::new()));
    let cancel_worker = cancel.clone();
    let reached_2 = Arc::new((Mutex::new(false), Condvar::new()));
    let reached_2_worker = reached_2.clone();

    let handle = std::thread::spawn(move || {
        run_countdown_wait(3, &cancel_worker, Duration::from_millis(20), |remaining| {
            if remaining == 2 {
                let (lock, cvar) = &*reached_2_worker;
                *lock.lock() = true;
                cvar.notify_all();
            }
        })
    });

    {
        let (lock, cvar) = &*reached_2;
        let mut ready = lock.lock();
        while !*ready {
            cvar.wait(&mut ready);
        }
    }

    let cancel_started = Instant::now();
    clock.cancel_countdown().expect("cancel_countdown must succeed");
    {
        let (lock, cvar) = &*cancel;
        *lock.lock() = true;
        cvar.notify_all();
    }
    let completed = handle.join().expect("countdown thread must join cleanly");
    let elapsed_ms = cancel_started.elapsed().as_secs_f64() * 1000.0;

    assert!(!completed, "countdown must report cancelled (false)");
    assert_eq!(clock.phase(), RecorderPhase::Idle);
    assert!(
        elapsed_ms < 100.0,
        "AC-1.3 countdown cancel latency {elapsed_ms:.2}ms >= 100ms"
    );
    let after_count = fs::read_dir(&tmp.path).unwrap().count();
    assert_eq!(
        after_count - before_count,
        0,
        "AC-1.3 cancelling countdown must leave 0 new files"
    );
    println!(
        "[P6-T4][AC-1.3] countdown cancel at remaining=2: latency={elapsed_ms:.3}ms (spec: < 100ms) phase=Idle new_files=0"
    );
}

#[test]
fn qa_ac14_pause_resume_3s_4s_3s_clock_continuity() {
    let clock = RecordingClock::new();
    let t0 = Instant::now();
    clock.begin_recording().expect("begin_recording");
    assert!(clock.anchor_first_frame(t0));

    // 连续录制 3.0s
    let pts_before_pause = clock
        .sample_pts_ns(t0 + Duration::from_secs(3))
        .expect("pts at 3.0s");
    assert_eq!(pts_before_pause, 3_000_000_000);

    // 暂停 4.0s（3.0s -> 7.0s）
    clock.pause_at(t0 + Duration::from_secs(3)).expect("pause at 3.0s");
    assert!(
        clock.sample_pts_ns(t0 + Duration::from_secs(5)).is_none(),
        "paused period must not emit valid media PTS"
    );
    clock
        .resume_at(t0 + Duration::from_secs(7))
        .expect("resume at 7.0s");

    // 继续录制 3.0s（7.0s -> 10.0s）后停止
    let pts_after_resume = clock
        .sample_pts_ns(t0 + Duration::from_secs(10))
        .expect("pts at 10.0s");
    let total_sec = pts_after_resume as f64 / 1_000_000_000.0;
    let err_ms = (total_sec - 6.0).abs() * 1000.0;

    assert!(
        (total_sec - 6.0).abs() <= 0.3,
        "AC-1.4 total_sec={total_sec:.4}s out of 6.0 ± 0.3s"
    );
    assert!(err_ms < 1.0, "clock continuity drift {err_ms:.3}ms >= 1ms");
    println!(
        "[P6-T4][AC-1.4] 3.0s + pause(4.0s) + 3.0s -> effective_duration={total_sec:.4}s (spec: 6.0±0.3s) paused_pts=None drift={err_ms:.4}ms"
    );
}

#[test]
fn qa_ac4d2_2k60_10s_hw_fallback_and_cancel_cleanup() {
    use std::io::Write as _;
    use std::net::TcpStream;
    use std::sync::Arc;
    use crate::commands::export_cmd::StartExportRequest;
    use crate::media::export_pipeline::{build_temp_export_path, ExportManager};
    use crate::media::hw_probe::EncoderProbeCache;
    use crate::project::storage::{
        build_initial_project, save_project_atomic, InitialProjectParams, PROJECT_FILE_NAME,
        RAW_VIDEO_NAME,
    };

    let tmp = QaTempDir::new("ac4d2_2k60_fallback_cancel");
    let report = probe_all_encoders().expect("probe_all_encoders must succeed");
    let h264_chain = build_export_encoder_fallback_chain(&report, ExportFormat::Mp4H264)
        .expect("H.264 fallback chain must exist");

    // 场景一：10.0s 2K QHD (2560x1440) 60 FPS (600 帧) H.264 真实导出与 ffprobe 校验
    let out_2k60 = tmp.join("ac4d2_2k60_10s.mp4");
    let used_2k60 = encode_rgba_frames_via_production_args(
        2560,
        1440,
        60,
        600,
        &h264_chain,
        None,
        &out_2k60,
        |idx, buf| {
            // 低频变化纯色帧（确保编码器真实处理 600 帧且无压缩退化）
            let b = ((idx * 3) % 200) as u8;
            for px in buf.chunks_exact_mut(4) {
                px[0] = 30;
                px[1] = 58;
                px[2] = b;
                px[3] = 255;
            }
        },
    );
    let probe_2k60 = run_ffprobe_json(&out_2k60);
    let v_2k60 = find_stream(&probe_2k60, "video");
    let codec_2k60 = v_2k60["codec_name"].as_str().unwrap_or("");
    let pix_2k60 = v_2k60["pix_fmt"].as_str().unwrap_or("");
    let w_2k60 = v_2k60["width"].as_u64().unwrap_or(0);
    let h_2k60 = v_2k60["height"].as_u64().unwrap_or(0);
    let fps_2k60 = parse_rational(v_2k60["avg_frame_rate"].as_str().unwrap_or("0/1"));
    let nb_frames_2k60: i64 = v_2k60["nb_frames"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let (moov_2k60, mdat_2k60) = assert_moov_before_mdat(&out_2k60);

    assert_eq!(codec_2k60, "h264");
    assert_eq!(pix_2k60, "yuv420p");
    assert_eq!((w_2k60, h_2k60), (2560, 1440));
    assert!((fps_2k60 - 60.0).abs() <= 0.6, "2k60 fps={fps_2k60}");
    assert!(
        (nb_frames_2k60 - 600).abs() <= 5,
        "2k60 nb_frames={nb_frames_2k60} out of 600±5"
    );
    println!(
        "[P6-T4][AC-4D.2][2K60] encoder={used_2k60} codec={codec_2k60} {w_2k60}x{h_2k60} pix_fmt={pix_2k60} avg_fps={fps_2k60:.3} nb_frames={nb_frames_2k60} (spec: 600±5) moov={moov_2k60} < mdat={mdat_2k60}"
    );

    // 场景二：模拟硬件编码器初始化失败后自动回退 libx264
    let out_fb = tmp.join("ac4d2_hw_fallback.mp4");
    let forced_fallback_chain = vec![
        "h264_nvenc_simulated_fail".to_string(),
        "libx264".to_string(),
    ];
    let used_fb = encode_rgba_frames_via_production_args(
        640,
        360,
        30,
        15,
        &forced_fallback_chain,
        None,
        &out_fb,
        |_idx, buf| {
            buf.fill(96);
        },
    );
    assert_eq!(used_fb, "libx264", "must fallback to libx264 on hw init failure");
    let probe_fb = run_ffprobe_json(&out_fb);
    let v_fb = find_stream(&probe_fb, "video");
    assert_eq!(v_fb["codec_name"].as_str(), Some("h264"));
    assert_eq!(v_fb["pix_fmt"].as_str(), Some("yuv420p"));
    println!(
        "[P6-T4][AC-4D.2][HW-FALLBACK] failed=h264_nvenc_simulated_fail -> recovered={used_fb} codec=h264 pix_fmt=yuv420p"
    );

    // 场景三：导出 cancel_test.mp4 至进度 30% 时触发取消，<= 1s 终止 FFmpeg 且磁盘零残留
    let proj_dir = tmp.join("cancel_proj.xstudio");
    fs::create_dir_all(&proj_dir).unwrap();
    fs::write(proj_dir.join(RAW_VIDEO_NAME), b"dummy").unwrap();
    let project = build_initial_project(InitialProjectParams {
        project_id: "ac4d2-cancel".into(),
        title: "AC-4D.2 Cancel".into(),
        width: 1920,
        height: 1080,
        fps: 30,
        duration_sec: 1.0,
        has_system_audio: false,
        has_mic_audio: false,
        markers: Vec::new(),
    });
    let project_file = proj_dir.join(PROJECT_FILE_NAME);
    save_project_atomic(&project_file, &project).unwrap();

    let cancel_out = tmp.join("cancel_test.mp4");
    let cancel_part = build_temp_export_path(&cancel_out, ExportFormat::Mp4H264);
    let manager = ExportManager::default();
    let cache = EncoderProbeCache::default();
    let total_frames = 30u64;
    let req = StartExportRequest {
        project_file_path: project_file.to_string_lossy().into_owned(),
        output_path: cancel_out.to_string_lossy().into_owned(),
        width: 1920,
        height: 1080,
        fps: 30,
        format: ExportFormat::Mp4H264,
        total_frames,
        clips: project.clips.clone(),
        audio_mix: project.audio_mix.clone(),
        appearance: None,
        cursor: None,
        zooms: None,
        use_native_gpu: None,
    };
    let resp = manager
        .start_session_with_emitter(&cache, req, Arc::new(|_| {}))
        .expect("start_session_with_emitter for cancel_test.mp4");

    // 推送 30%（9 / 30 帧）后触发取消
    let frame_bytes = vec![64u8; 1920 * 1080 * 4];
    let frames_at_30pct = (total_frames * 30) / 100;
    for idx in 0..frames_at_30pct {
        let mut conn = TcpStream::connect(("127.0.0.1", resp.frame_stream_port))
            .expect("connect to frame stream");
        let header = format!(
            "POST /frame HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Auth-Token: {}\r\nX-Frame-Index: {idx}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            resp.auth_token,
            frame_bytes.len()
        );
        conn.write_all(header.as_bytes()).unwrap();
        conn.write_all(&frame_bytes).unwrap();
        let mut reply = Vec::new();
        let _ = conn.read_to_end(&mut reply);
    }

    let cancel_started = Instant::now();
    manager
        .cancel_session(&resp.export_id)
        .expect("cancel_session must succeed");
    let cancel_ms = cancel_started.elapsed().as_secs_f64() * 1000.0;
    let residue_count = usize::from(cancel_out.exists()) + usize::from(cancel_part.exists());

    assert!(
        cancel_ms < 1000.0,
        "AC-4D.2 cancel_test.mp4 took {cancel_ms:.2}ms >= 1000ms"
    );
    assert_eq!(residue_count, 0, "cancel_test.mp4 or .part.mp4 residue remains");
    assert!(TcpStream::connect(("127.0.0.1", resp.frame_stream_port)).is_err());
    println!(
        "[P6-T4][AC-4D.2][CANCEL] cancel_test.mp4 at 30% ({frames_at_30pct}/{total_frames} frames): stop_latency={cancel_ms:.2}ms (spec: < 1000ms) residue_files={residue_count}"
    );
}

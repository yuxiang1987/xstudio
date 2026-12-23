use std::collections::{BTreeMap, HashMap};
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{bounded, RecvTimeoutError, Sender, SendTimeoutError};
use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::commands::error::{AppError, AppErrorCode};
use crate::commands::export_cmd::{StartExportRequest, StartExportResponse};
use crate::commands::project_cmd::SavedFileResponse;
use crate::media::ffmpeg_cmd::{resolve_media_binary, spawn_media_command};
use crate::media::gpu_compositor::{GpuExportCompositor, READBACK_SLOTS};
use crate::media::hw_probe::{encoder_export_args, EncoderProbeCache};
use crate::media::scene_eval::{evaluate_frame_scene, PointerTrackEngine, TimelineMap};
use crate::project::schema::{
    AudioMixConfig, ExportFormat, PointerTrackFile, ProjectSchema, TimelineClip,
};
use crate::project::storage::resolve_project_dir;

const EVENT_EXPORT_PROGRESS: &str = "export://progress";
const EARLY_EXPORT_FALLBACK_FRAME_LIMIT: u64 = 5;
const ALLOWED_EXPORT_RESOLUTIONS: [(u32, u32); 12] = [
    // 1080p
    (1920, 1080),
    (1080, 1920),
    (1080, 1080),
    (1440, 1080),
    // 2K QHD
    (2560, 1440),
    (1440, 2560),
    (1440, 1440),
    (1920, 1440),
    // 4K UHD
    (3840, 2160),
    (2160, 3840),
    (2160, 2160),
    (2880, 2160),
];
const WIN_ERROR_SHARING_VIOLATION: i32 = 32;
const WIN_ERROR_LOCK_VIOLATION: i32 = 33;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100); // 10Hz
const AUTH_TOKEN_LEN: usize = 32;
const STREAM_IO_TIMEOUT: Duration = Duration::from_millis(200);
const CHANNEL_POLL_TIMEOUT: Duration = Duration::from_millis(50);
const MAX_HTTP_HEADER_BYTES: usize = 8192;
const MAX_IN_FLIGHT: usize = 2;
const LARGE_FRAME_THRESHOLD_BYTES: usize = 16 * 1024 * 1024;
const DEFAULT_FRAME_POOL_SIZE: usize = MAX_IN_FLIGHT + 2;
const LARGE_FRAME_MAX_IN_FLIGHT: usize = 1;
const LARGE_FRAME_POOL_SIZE: usize = 2;
const CORS_HEADERS: &str = "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: X-Auth-Token, Content-Type, X-Frame-Index\r\nAccess-Control-Max-Age: 600\r\n";

/// 按单帧 RGBA 字节数动态收敛并发在途数、帧缓冲池大小与乱序重排窗口。
/// 4K（3840x2160x4 = 33,177,600 B，约 31.64 MiB）等大帧场景下收敛为双缓冲，
/// 配合 `serve_source_stream` 单缓冲将 Rust 侧大帧缓冲控制在约 94.92 MiB。
fn compute_export_buffer_budget(frame_bytes: usize) -> (usize, usize, u64) {
    if frame_bytes > LARGE_FRAME_THRESHOLD_BYTES {
        (
            LARGE_FRAME_MAX_IN_FLIGHT,
            LARGE_FRAME_POOL_SIZE,
            LARGE_FRAME_POOL_SIZE as u64,
        )
    } else {
        (
            MAX_IN_FLIGHT,
            DEFAULT_FRAME_POOL_SIZE,
            DEFAULT_FRAME_POOL_SIZE as u64,
        )
    }
}

static EXPORT_SEQ: AtomicU64 = AtomicU64::new(1);

type ProgressEmitter = Arc<dyn Fn(ExportProgressPayload) + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExportProgressPayload {
    export_id: String,
    encoded_frames: u64,
    total_frames: u64,
    percent: f64,
    speed_fps: f64,
    active_encoder: String,
}

#[derive(Debug, Clone, PartialEq)]
struct DecodeSegment {
    source_start: f64,
    frame_count: u64,
}

#[derive(Debug, Clone)]
struct ExportSourceMedia {
    video_path: PathBuf,
    system_audio_path: Option<PathBuf>,
    mic_audio_path: Option<PathBuf>,
    pointer_path: Option<PathBuf>,
    decode_width: u32,
    decode_height: u32,
    project: ProjectSchema,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFilterPlan {
    pub inputs: Vec<PathBuf>,
    pub filter_complex: String,
    pub output_label: &'static str,
}

#[link(name = "bcrypt")]
extern "system" {
    fn BCryptGenRandom(
        h_algorithm: *mut std::ffi::c_void,
        pb_buffer: *mut u8,
        cb_buffer: u32,
        dw_flags: u32,
    ) -> i32;
}

const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;

fn fill_os_random(buf: &mut [u8]) -> bool {
    // SAFETY: 传入有效可写缓冲区及长度，使用系统首选 CSPRNG（h_algorithm 为空且指定 BCRYPT_USE_SYSTEM_PREFERRED_RNG）。
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    status == 0
}

fn generate_auth_token(seq: u64) -> String {
    let mut bytes = [0u8; AUTH_TOKEN_LEN / 2];
    if !fill_os_random(&mut bytes) {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = u64::from(std::process::id());
        let mut h1 = RandomState::new().build_hasher();
        h1.write_u128(nanos);
        h1.write_u64(pid);
        h1.write_u64(seq);
        let mut h2 = RandomState::new().build_hasher();
        h2.write_u64(seq.rotate_left(17));
        h2.write_u128(nanos.rotate_left(37));
        h2.write_u64(pid.rotate_left(9));
        bytes[..8].copy_from_slice(&h1.finish().to_le_bytes());
        bytes[8..].copy_from_slice(&h2.finish().to_le_bytes());
    }
    let mut out = String::with_capacity(AUTH_TOKEN_LEN);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn build_temp_export_path(output_path: &Path, format: ExportFormat) -> PathBuf {
    let mut os = output_path.as_os_str().to_os_string();
    let suffix = match format {
        ExportFormat::M4aAudio => ".part.m4a",
        ExportFormat::Mp4H264 | ExportFormat::Mp4Hevc => ".part.mp4",
        ExportFormat::Gif => ".part.gif",
    };
    os.push(suffix);
    PathBuf::from(os)
}

fn build_gif_stage_mp4_path(output_path: &Path) -> PathBuf {
    let mut os = output_path.as_os_str().to_os_string();
    os.push(".gif-stage.mp4");
    PathBuf::from(os)
}

fn build_gif_palette_path(output_path: &Path) -> PathBuf {
    let mut os = output_path.as_os_str().to_os_string();
    os.push(".gif-palette.png");
    PathBuf::from(os)
}

fn is_lock_io_error(err: &std::io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(WIN_ERROR_SHARING_VIOLATION | WIN_ERROR_LOCK_VIOLATION)
    )
}

pub fn check_output_file_writable(output_path: &Path) -> Result<(), AppError> {
    if output_path.as_os_str().is_empty() {
        return Err(AppError {
            code: AppErrorCode::ProjectIoError,
            message: "导出目标路径不能为空".into(),
            detail: None,
        });
    }
    if output_path.is_dir() {
        return Err(AppError {
            code: AppErrorCode::ProjectIoError,
            message: "导出目标路径不能是目录".into(),
            detail: Some(output_path.display().to_string()),
        });
    }
    if let Some(parent) = output_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|err| AppError {
            code: AppErrorCode::ProjectIoError,
            message: "创建导出目标目录失败".into(),
            detail: Some(format!("{}: {err}", parent.display())),
        })?;
    }
    if output_path.exists() {
        if let Err(err) = OpenOptions::new()
            .write(true)
            .create(false)
            .share_mode(0)
            .open(output_path)
        {
            if is_lock_io_error(&err) {
                return Err(AppError {
                    code: AppErrorCode::OutputFileLocked,
                    message: "目标文件正被其他程序占用，请关闭后重试或另存为其他文件名".into(),
                    detail: Some(format!("{}: {err}", output_path.display())),
                });
            }
            return Err(AppError {
                code: AppErrorCode::ProjectIoError,
                message: "无法写入导出目标文件".into(),
                detail: Some(format!("{}: {err}", output_path.display())),
            });
        }
    } else {
        let probe_dir = output_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let probe_path =
            probe_dir.join(format!(".xstudio_write_probe_{}_{nanos}.tmp", std::process::id()));
        let probe_res = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe_path);
        match probe_res {
            Ok(file) => {
                drop(file);
                let _ = std::fs::remove_file(&probe_path);
            }
            Err(err) => {
                return Err(AppError {
                    code: AppErrorCode::ProjectIoError,
                    message: "无法在导出目标目录创建文件".into(),
                    detail: Some(format!("{}: {err}", probe_dir.display())),
                });
            }
        }
    }
    Ok(())
}

fn atomic_replace_export_file(temp_path: &Path, output_path: &Path) -> Result<(), AppError> {
    if let Err(err) = std::fs::rename(temp_path, output_path) {
        let _ = std::fs::remove_file(temp_path);
        let code = if is_lock_io_error(&err) {
            AppErrorCode::OutputFileLocked
        } else {
            AppErrorCode::ProjectIoError
        };
        let message = if code == AppErrorCode::OutputFileLocked {
            "目标文件正被其他程序占用，无法完成替换"
        } else {
            "原子替换导出目标文件失败"
        };
        return Err(AppError {
            code,
            message: message.into(),
            detail: Some(err.to_string()),
        });
    }
    Ok(())
}

/// 当源分辨率大于输出分辨率时，等比缩小至不超过输出尺寸的正偶数宽高，
/// 避免将 4K (31.64 MB/帧) 裸 RGBA 经本地回环送入 1080p 导出管线。
fn compute_decode_dimensions(src_w: u32, src_h: u32, out_w: u32, out_h: u32) -> (u32, u32) {
    let sw = if src_w > 0 { src_w } else { out_w }.max(2);
    let sh = if src_h > 0 { src_h } else { out_h }.max(2);
    let ow = out_w.max(2);
    let oh = out_h.max(2);

    let (w, h) = if sw <= ow && sh <= oh {
        (sw, sh)
    } else {
        let scale = (ow as f64 / sw as f64).min(oh as f64 / sh as f64);
        let scaled_w = ((sw as f64 * scale).round() as u32).clamp(2, ow);
        let scaled_h = ((sh as f64 * scale).round() as u32).clamp(2, oh);
        (scaled_w, scaled_h)
    };

    let even_w = (w & !1).max(2);
    let even_h = (h & !1).max(2);
    (even_w, even_h)
}

/// 按前端 `TimelineMap.findSegmentAtOutput` 同源规则将 `0..total_frames` 精确分配到有效 `TimelineClip`。
/// 返回分段 `frame_count` 总和严格等于 `total_frames`。
fn plan_clip_decode_segments(
    clips: &[TimelineClip],
    fps: u32,
    total_frames: u64,
) -> Vec<DecodeSegment> {
    if total_frames == 0 {
        return Vec::new();
    }

    let safe_fps = fps.max(1) as f64;
    let mut valid_clips: Vec<(f64, f64, f64, f64)> = Vec::new();
    let mut cursor = 0.0f64;
    for clip in clips {
        let dur = (clip.source_end - clip.source_start).max(0.0);
        if dur <= 0.0 {
            continue;
        }
        valid_clips.push((clip.source_start, clip.source_end, cursor, cursor + dur));
        cursor += dur;
    }

    if valid_clips.is_empty() {
        return vec![DecodeSegment {
            source_start: 0.0,
            frame_count: total_frames,
        }];
    }

    let total_duration = cursor;
    let mut segments: Vec<DecodeSegment> = Vec::new();
    let mut active_clip_idx: Option<usize> = None;

    for frame_idx in 0..total_frames {
        let output_time = ((frame_idx as f64) / safe_fps).clamp(0.0, total_duration);
        let mut low = 0usize;
        let mut high = valid_clips.len() - 1;
        let mut chosen = valid_clips.len() - 1;
        while low <= high {
            let mid = (low + high) / 2;
            let (_, _, out_start, out_end) = valid_clips[mid];
            if output_time < out_start {
                if mid == 0 {
                    chosen = 0;
                    break;
                }
                high = mid - 1;
            } else if output_time >= out_end && mid < valid_clips.len() - 1 {
                low = mid + 1;
            } else {
                chosen = mid;
                break;
            }
        }

        let (src_start, src_end, out_start, out_end) = valid_clips[chosen];
        let clamped_out = output_time.clamp(out_start, out_end);
        let source_time = (src_start + (clamped_out - out_start)).clamp(src_start, src_end);

        if active_clip_idx == Some(chosen) {
            if let Some(last) = segments.last_mut() {
                last.frame_count += 1;
                continue;
            }
        }

        active_clip_idx = Some(chosen);
        segments.push(DecodeSegment {
            source_start: source_time,
            frame_count: 1,
        });
    }

    segments
}

/// 构造顺序解码 FFmpeg 参数。
/// 不使用 `-hwaccel auto`：本机实测输出裸 RGBA 管道时硬件解码 GPU->CPU 读回比软解慢 3.5 倍。
/// 不使用 `-t`，仅通过 `-frames:v` 精确控制每段输出帧数，避免小数舍入提前截断。
fn build_decode_ffmpeg_args(
    video_path: &Path,
    segment: &DecodeSegment,
    fps: u32,
    decode_width: u32,
    decode_height: u32,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
    ];
    if segment.source_start > 1e-6 {
        args.push("-ss".to_string());
        args.push(format!("{:.6}", segment.source_start));
    }
    args.extend([
        "-i".to_string(),
        video_path.to_string_lossy().into_owned(),
        "-vf".to_string(),
        format!(
            "fps={},scale={decode_width}:{decode_height}:flags=bilinear",
            fps.max(1)
        ),
        "-frames:v".to_string(),
        segment.frame_count.to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        "rgba".to_string(),
        "pipe:1".to_string(),
    ]);
    args
}

/// 构造原生 GPU 管线使用的 NV12 解码 FFmpeg 参数。
/// 直接输出 `-pix_fmt nv12` 将解码管道带宽降低 62.5%，并在源尺寸等于解码尺寸时跳过 `scale` 滤镜。
fn build_decode_nv12_ffmpeg_args(
    video_path: &Path,
    segment: &DecodeSegment,
    fps: u32,
    src_width: u32,
    src_height: u32,
    decode_width: u32,
    decode_height: u32,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
    ];
    if segment.source_start > 1e-6 {
        args.push("-ss".to_string());
        args.push(format!("{:.6}", segment.source_start));
    }
    let vf = if src_width == decode_width && src_height == decode_height {
        format!("fps={}", fps.max(1))
    } else {
        format!(
            "fps={},scale={decode_width}:{decode_height}:flags=bilinear",
            fps.max(1)
        )
    };
    args.extend([
        "-i".to_string(),
        video_path.to_string_lossy().into_owned(),
        "-vf".to_string(),
        vf,
        "-frames:v".to_string(),
        segment.frame_count.to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        "nv12".to_string(),
        "pipe:1".to_string(),
    ]);
    args
}

fn format_gain(volume_percent: f64) -> String {
    let clamped = (volume_percent / 100.0).clamp(0.0, 1.5);
    format!("{clamped:.4}")
}

fn build_concat_chain(
    input_idx: usize,
    prefix: &str,
    clips: &[&TimelineClip],
    out_label: &str,
) -> String {
    if clips.is_empty() {
        return format!("[{input_idx}:a]asetpts=PTS-STARTPTS[{out_label}]");
    }
    let mut parts = Vec::with_capacity(clips.len() + 1);
    let mut labels = String::new();
    for (i, clip) in clips.iter().enumerate() {
        let label = format!("[{prefix}_{i}]");
        parts.push(format!(
            "[{input_idx}:a]atrim=start={:.6}:end={:.6},asetpts=PTS-STARTPTS{label}",
            clip.source_start.max(0.0),
            clip.source_end.max(0.0),
        ));
        labels.push_str(&label);
    }
    parts.push(format!(
        "{labels}concat=n={}:v=0:a=1[{out_label}]",
        clips.len()
    ));
    parts.join(";")
}

/// 按 `docs/TDD.md:869-877` 构造 4 种音轨存在性组合的 FFmpeg 动态滤镜图。
pub fn build_audio_filter_plan(
    base_input_index: usize,
    system_audio: Option<&Path>,
    mic_audio: Option<&Path>,
    clips: &[TimelineClip],
    audio_mix: &AudioMixConfig,
) -> Option<AudioFilterPlan> {
    let valid_clips: Vec<&TimelineClip> = clips
        .iter()
        .filter(|c| c.source_end > c.source_start)
        .collect();
    let sys_gain = format_gain(audio_mix.system_volume);
    let mic_gain = format_gain(audio_mix.mic_volume);

    match (system_audio, mic_audio) {
        (Some(sys), Some(mic)) => {
            let sys_chain = build_concat_chain(base_input_index, "sys", &valid_clips, "sys_cat");
            let mic_chain =
                build_concat_chain(base_input_index + 1, "mic", &valid_clips, "mic_cat");
            let mix_chain = if audio_mix.ducking_enabled {
                format!(
                    "[mic_cat]asplit=2[mic_sc][mic_pre];[mic_pre]volume={mic_gain}[mic_main];[sys_cat]volume={sys_gain}[sys_vol];[sys_vol][mic_sc]sidechaincompress=threshold=0.0178:ratio=4:attack=60:release=350:level_sc=1:mix=0.88[sys_ducked];[sys_ducked][mic_main]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.891:attack=5:release=50[aout]"
                )
            } else {
                format!(
                    "[sys_cat]volume={sys_gain}[sys_vol];[mic_cat]volume={mic_gain}[mic_main];[sys_vol][mic_main]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.891[aout]"
                )
            };
            Some(AudioFilterPlan {
                inputs: vec![sys.to_path_buf(), mic.to_path_buf()],
                filter_complex: format!("{sys_chain};{mic_chain};{mix_chain}"),
                output_label: "[aout]",
            })
        }
        (Some(sys), None) => {
            let sys_chain = build_concat_chain(base_input_index, "sys", &valid_clips, "sys_cat");
            Some(AudioFilterPlan {
                inputs: vec![sys.to_path_buf()],
                filter_complex: format!(
                    "{sys_chain};[sys_cat]volume={sys_gain},alimiter=limit=0.891[aout]"
                ),
                output_label: "[aout]",
            })
        }
        (None, Some(mic)) => {
            let mic_chain = build_concat_chain(base_input_index, "mic", &valid_clips, "mic_cat");
            Some(AudioFilterPlan {
                inputs: vec![mic.to_path_buf()],
                filter_complex: format!(
                    "{mic_chain};[mic_cat]volume={mic_gain},alimiter=limit=0.891[aout]"
                ),
                output_label: "[aout]",
            })
        }
        (None, None) => None,
    }
}

pub fn build_export_ffmpeg_args(
    width: u32,
    height: u32,
    fps: u32,
    encoder: &str,
    audio_plan: Option<&AudioFilterPlan>,
    temp_output_path: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        "rgba".to_string(),
        "-s".to_string(),
        format!("{width}x{height}"),
        "-r".to_string(),
        fps.max(1).to_string(),
        "-i".to_string(),
        "pipe:0".to_string(),
    ];
    if let Some(plan) = audio_plan {
        for input in &plan.inputs {
            args.push("-i".to_string());
            args.push(input.to_string_lossy().into_owned());
        }
        args.push("-filter_complex".to_string());
        args.push(plan.filter_complex.clone());
        args.extend([
            "-map".to_string(),
            "0:v:0".to_string(),
            "-map".to_string(),
            plan.output_label.to_string(),
        ]);
    }
    args.extend(["-c:v".to_string(), encoder.to_string()]);
    args.extend(encoder_export_args(encoder).iter().map(|s| (*s).to_string()));
    let out_pix_fmt = if matches!(encoder, "h264_mf" | "hevc_mf") {
        "nv12"
    } else {
        "yuv420p"
    };
    args.extend([
        "-vf".to_string(),
        "scale=out_color_matrix=bt709:out_range=tv".to_string(),
        "-pix_fmt".to_string(),
        out_pix_fmt.to_string(),
        "-colorspace".to_string(),
        "bt709".to_string(),
        "-color_primaries".to_string(),
        "bt709".to_string(),
        "-color_trc".to_string(),
        "bt709".to_string(),
        "-color_range".to_string(),
        "tv".to_string(),
    ]);
    if audio_plan.is_some() {
        args.extend([
            "-c:a".to_string(),
            "aac".to_string(),
            "-b:a".to_string(),
            "192k".to_string(),
            "-ar".to_string(),
            "48000".to_string(),
        ]);
    }
    args.extend([
        "-movflags".to_string(),
        "+faststart".to_string(),
        "-y".to_string(),
        temp_output_path.to_string_lossy().into_owned(),
    ]);
    args
}

/// 构造原生 GPU 导出管线使用的 NV12 直通编码 FFmpeg 参数。
/// GPU Compute Shader 已直接输出 BT.709 TV range NV12，省去 CPU swscale 色彩空间转换。
pub fn build_export_nv12_ffmpeg_args(
    width: u32,
    height: u32,
    fps: u32,
    encoder: &str,
    audio_plan: Option<&AudioFilterPlan>,
    temp_output_path: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        "nv12".to_string(),
        "-s".to_string(),
        format!("{width}x{height}"),
        "-r".to_string(),
        fps.max(1).to_string(),
        "-i".to_string(),
        "pipe:0".to_string(),
    ];
    if let Some(plan) = audio_plan {
        for input in &plan.inputs {
            args.push("-i".to_string());
            args.push(input.to_string_lossy().into_owned());
        }
        args.push("-filter_complex".to_string());
        args.push(plan.filter_complex.clone());
        args.extend([
            "-map".to_string(),
            "0:v:0".to_string(),
            "-map".to_string(),
            plan.output_label.to_string(),
        ]);
    }
    args.extend(["-c:v".to_string(), encoder.to_string()]);
    args.extend(encoder_export_args(encoder).iter().map(|s| (*s).to_string()));
    let out_pix_fmt = if matches!(encoder, "libx264" | "libx265") {
        "yuv420p"
    } else {
        "nv12"
    };
    args.extend([
        "-pix_fmt".to_string(),
        out_pix_fmt.to_string(),
        "-colorspace".to_string(),
        "bt709".to_string(),
        "-color_primaries".to_string(),
        "bt709".to_string(),
        "-color_trc".to_string(),
        "bt709".to_string(),
        "-color_range".to_string(),
        "tv".to_string(),
    ]);
    if audio_plan.is_some() {
        args.extend([
            "-c:a".to_string(),
            "aac".to_string(),
            "-b:a".to_string(),
            "192k".to_string(),
            "-ar".to_string(),
            "48000".to_string(),
        ]);
    }
    args.extend([
        "-movflags".to_string(),
        "+faststart".to_string(),
        "-y".to_string(),
        temp_output_path.to_string_lossy().into_owned(),
    ]);
    args
}

pub fn build_gif_palettegen_ffmpeg_args(
    stage_mp4_path: &Path,
    palette_path: &Path,
) -> Vec<String> {
    vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-i".to_string(),
        stage_mp4_path.to_string_lossy().into_owned(),
        "-vf".to_string(),
        "palettegen=stats_mode=diff".to_string(),
        "-y".to_string(),
        palette_path.to_string_lossy().into_owned(),
    ]
}

pub fn build_gif_paletteuse_ffmpeg_args(
    stage_mp4_path: &Path,
    palette_path: &Path,
    temp_gif_path: &Path,
) -> Vec<String> {
    vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-i".to_string(),
        stage_mp4_path.to_string_lossy().into_owned(),
        "-i".to_string(),
        palette_path.to_string_lossy().into_owned(),
        "-lavfi".to_string(),
        "paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle".to_string(),
        "-loop".to_string(),
        "0".to_string(),
        "-y".to_string(),
        temp_gif_path.to_string_lossy().into_owned(),
    ]
}

pub fn build_m4a_export_ffmpeg_args(
    audio_plan: &AudioFilterPlan,
    temp_output_path: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
    ];
    for input in &audio_plan.inputs {
        args.push("-i".to_string());
        args.push(input.to_string_lossy().into_owned());
    }
    args.extend([
        "-filter_complex".to_string(),
        audio_plan.filter_complex.clone(),
        "-map".to_string(),
        audio_plan.output_label.to_string(),
        "-vn".to_string(),
        "-c:a".to_string(),
        "aac".to_string(),
        "-b:a".to_string(),
        "256k".to_string(),
        "-ar".to_string(),
        "48000".to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        "-y".to_string(),
        temp_output_path.to_string_lossy().into_owned(),
    ]);
    args
}

pub fn build_save_raw_ffmpeg_args(
    video_path: &Path,
    system_audio: Option<&Path>,
    mic_audio: Option<&Path>,
    temp_output_path: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-i".to_string(),
        video_path.to_string_lossy().into_owned(),
    ];
    match (system_audio, mic_audio) {
        (Some(sys), Some(mic)) => {
            args.extend([
                "-i".to_string(),
                sys.to_string_lossy().into_owned(),
                "-i".to_string(),
                mic.to_string_lossy().into_owned(),
                "-filter_complex".to_string(),
                "[1:a][2:a]amix=inputs=2:duration=longest:normalize=0,alimiter=limit=0.891[aout]"
                    .to_string(),
                "-map".to_string(),
                "0:v:0".to_string(),
                "-map".to_string(),
                "[aout]".to_string(),
                "-c:v".to_string(),
                "copy".to_string(),
                "-c:a".to_string(),
                "aac".to_string(),
                "-b:a".to_string(),
                "192k".to_string(),
                "-ar".to_string(),
                "48000".to_string(),
            ]);
        }
        (Some(audio), None) | (None, Some(audio)) => {
            args.extend([
                "-i".to_string(),
                audio.to_string_lossy().into_owned(),
                "-map".to_string(),
                "0:v:0".to_string(),
                "-map".to_string(),
                "1:a:0".to_string(),
                "-c:v".to_string(),
                "copy".to_string(),
                "-c:a".to_string(),
                "aac".to_string(),
                "-b:a".to_string(),
                "192k".to_string(),
                "-ar".to_string(),
                "48000".to_string(),
            ]);
        }
        (None, None) => {
            args.extend([
                "-map".to_string(),
                "0:v:0".to_string(),
                "-c:v".to_string(),
                "copy".to_string(),
                "-an".to_string(),
            ]);
        }
    }
    args.extend([
        "-movflags".to_string(),
        "+faststart".to_string(),
        "-y".to_string(),
        temp_output_path.to_string_lossy().into_owned(),
    ]);
    args
}

fn validate_export_request(request: &StartExportRequest) -> Result<(), AppError> {
    if request.format == ExportFormat::M4aAudio {
        return Ok(());
    }
    if request.format == ExportFormat::Gif {
        if request.width < 64
            || request.height < 64
            || request.width > 3840
            || request.height > 2160
            || request.width % 2 != 0
            || request.height % 2 != 0
        {
            return Err(AppError {
                code: AppErrorCode::InvalidRegionBounds,
                message: "GIF 导出分辨率必须为 64~3840 范围内的正偶数宽高".into(),
                detail: Some(format!("{}x{}", request.width, request.height)),
            });
        }
        if !matches!(request.fps, 10 | 15 | 20 | 25 | 30) {
            return Err(AppError {
                code: AppErrorCode::InvalidStateTransition,
                message: "GIF 导出帧率仅支持 10 / 15 / 20 / 25 / 30 FPS".into(),
                detail: Some(request.fps.to_string()),
            });
        }
        if request.total_frames == 0 {
            return Err(AppError {
                code: AppErrorCode::InvalidStateTransition,
                message: "导出总帧数必须大于 0".into(),
                detail: None,
            });
        }
        return Ok(());
    }
    if !ALLOWED_EXPORT_RESOLUTIONS.contains(&(request.width, request.height)) {
        return Err(AppError {
            code: AppErrorCode::InvalidRegionBounds,
            message: "导出分辨率不在支持的 12 组正偶数分辨率（1080p / 2K / 4K）范围内".into(),
            detail: Some(format!("{}x{}", request.width, request.height)),
        });
    }
    if request.fps != 30 && request.fps != 60 {
        return Err(AppError {
            code: AppErrorCode::InvalidStateTransition,
            message: "导出帧率仅支持 30 FPS 或 60 FPS".into(),
            detail: Some(request.fps.to_string()),
        });
    }
    if request.total_frames == 0 {
        return Err(AppError {
            code: AppErrorCode::InvalidStateTransition,
            message: "导出总帧数必须大于 0".into(),
            detail: None,
        });
    }
    Ok(())
}

fn safe_join_normal(project_dir: &Path, relative_name: &str) -> Result<PathBuf, AppError> {
    let rel = Path::new(relative_name);
    for comp in rel.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(AppError {
                code: AppErrorCode::ProjectIoError,
                message: "工程清单包含非法媒体相对路径".into(),
                detail: Some(relative_name.to_string()),
            });
        }
    }
    Ok(project_dir.join(rel))
}

fn resolve_optional_audio(
    project_dir: &Path,
    enabled: bool,
    relative_name: Option<&str>,
) -> Result<Option<PathBuf>, AppError> {
    if !enabled {
        return Ok(None);
    }
    let Some(name) = relative_name.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let path = safe_join_normal(project_dir, name)?;
    if path.is_file() {
        Ok(Some(path))
    } else {
        Ok(None)
    }
}

fn resolve_export_source_media(
    project_file_path: &Path,
    out_w: u32,
    out_h: u32,
    require_video: bool,
) -> Result<ExportSourceMedia, AppError> {
    let canonical = std::fs::canonicalize(project_file_path).map_err(|err| AppError {
        code: AppErrorCode::ProjectIoError,
        message: "导出工程文件不存在或无法访问".into(),
        detail: Some(format!("{}: {err}", project_file_path.display())),
    })?;
    let project_dir = resolve_project_dir(&canonical)?;
    let raw = std::fs::read_to_string(&canonical).map_err(|err| AppError {
        code: AppErrorCode::ProjectIoError,
        message: "读取导出 project.xsc 失败".into(),
        detail: Some(format!("{}: {err}", canonical.display())),
    })?;
    let project: ProjectSchema = serde_json::from_str(&raw).map_err(|err| AppError {
        code: AppErrorCode::ProjectIoError,
        message: "解析导出 project.xsc 失败".into(),
        detail: Some(err.to_string()),
    })?;
    let video_path = safe_join_normal(&project_dir, &project.source_media.video_file)?;
    if require_video && !video_path.is_file() {
        return Err(AppError {
            code: AppErrorCode::ProjectIoError,
            message: "找不到导出源视频文件".into(),
            detail: Some(video_path.display().to_string()),
        });
    }
    let system_audio_path = resolve_optional_audio(
        &project_dir,
        project.source_media.has_system_audio,
        project.source_media.system_audio_file.as_deref(),
    )?;
    let mic_audio_path = resolve_optional_audio(
        &project_dir,
        project.source_media.has_mic_audio,
        project.source_media.mic_audio_file.as_deref(),
    )?;
    let pointer_path = if !project.source_media.pointer_file.trim().is_empty() {
        let p = safe_join_normal(&project_dir, &project.source_media.pointer_file)?;
        if p.is_file() {
            Some(p)
        } else {
            None
        }
    } else {
        None
    };
    let (decode_width, decode_height) = compute_decode_dimensions(
        project.source_media.width,
        project.source_media.height,
        out_w,
        out_h,
    );
    Ok(ExportSourceMedia {
        video_path,
        system_audio_path,
        mic_audio_path,
        pointer_path,
        decode_width,
        decode_height,
        project,
    })
}

pub fn save_raw_recording_to_mp4(
    project_file_path: &Path,
    target_mp4_path: &Path,
) -> Result<SavedFileResponse, AppError> {
    if target_mp4_path.as_os_str().is_empty() {
        return Err(AppError {
            code: AppErrorCode::ProjectIoError,
            message: "目标原片保存路径不能为空".into(),
            detail: None,
        });
    }
    let source = resolve_export_source_media(project_file_path, 0, 0, true)?;
    if target_mp4_path.exists() {
        if let (Ok(target_canon), Ok(video_canon)) = (
            std::fs::canonicalize(target_mp4_path),
            std::fs::canonicalize(&source.video_path),
        ) {
            if target_canon == video_canon {
                return Err(AppError {
                    code: AppErrorCode::OutputFileLocked,
                    message: "不能直接覆盖工程源视频文件 raw_screen.mp4，请选择其他保存路径".into(),
                    detail: Some(target_mp4_path.display().to_string()),
                });
            }
        }
    }
    check_output_file_writable(target_mp4_path)?;

    let ffmpeg_bin = resolve_media_binary("ffmpeg")?;
    let temp_path = build_temp_export_path(target_mp4_path, ExportFormat::Mp4H264);
    let args = build_save_raw_ffmpeg_args(
        &source.video_path,
        source.system_audio_path.as_deref(),
        source.mic_audio_path.as_deref(),
        &temp_path,
    );
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let child = spawn_media_command(
        &ffmpeg_bin,
        &arg_refs,
        Stdio::null(),
        Stdio::null(),
        Stdio::piped(),
    )
    .map_err(|err| AppError {
        code: AppErrorCode::EncoderInitFailed,
        message: "启动原片封装 FFmpeg 子进程失败".into(),
        detail: Some(err),
    })?;

    let output = child.wait_with_output().map_err(|err| {
        let _ = std::fs::remove_file(&temp_path);
        AppError {
            code: AppErrorCode::EncoderInitFailed,
            message: "等待原片封装 FFmpeg 进程退出失败".into(),
            detail: Some(err.to_string()),
        }
    })?;

    if !output.status.success() {
        let _ = std::fs::remove_file(&temp_path);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(AppError {
            code: AppErrorCode::EncoderInitFailed,
            message: format!("保存原片失败（FFmpeg 退出码 {:?}）", output.status.code()),
            detail: if stderr.is_empty() { None } else { Some(stderr) },
        });
    }

    atomic_replace_export_file(&temp_path, target_mp4_path)?;
    let file_size_bytes = std::fs::metadata(target_mp4_path)
        .map(|m| m.len())
        .unwrap_or(0);
    Ok(SavedFileResponse {
        output_path: target_mp4_path.to_string_lossy().into_owned(),
        file_size_bytes,
    })
}

fn is_frame_index_in_window(
    frame_index: u64,
    next_expected: u64,
    total_frames: u64,
    reorder_window: u64,
) -> bool {
    frame_index >= next_expected
        && frame_index < total_frames
        && frame_index < next_expected.saturating_add(reorder_window)
}

/// 支持取消与结束标志的 `read_exact`：超时后检查标志并继续读取剩余字节。
/// 返回 `Ok(true)` 表示读满 `buf`，`Ok(false)` 表示在读取 0 字节前遇到正常 EOF 或 `finish_flag`。
fn read_exact_stoppable(
    stream: &mut impl Read,
    buf: &mut [u8],
    cancel_flag: &AtomicBool,
    finish_flag: Option<&AtomicBool>,
) -> Result<bool, String> {
    let mut offset = 0usize;
    while offset < buf.len() {
        if cancel_flag.load(Ordering::Acquire) {
            return Err("导出已取消".into());
        }
        if finish_flag.is_some_and(|f| f.load(Ordering::Acquire)) {
            if offset == 0 {
                return Ok(false);
            }
            return Err("导出帧流在会话结束时未读完".into());
        }
        match stream.read(&mut buf[offset..]) {
            Ok(0) => {
                if offset == 0 {
                    return Ok(false);
                }
                return Err("导出帧流意外提前断开".into());
            }
            Ok(n) => offset += n,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(err) => {
                if cancel_flag.load(Ordering::Acquire) {
                    return Err("导出已取消".into());
                }
                if finish_flag.is_some_and(|f| f.load(Ordering::Acquire)) {
                    if offset == 0 {
                        return Ok(false);
                    }
                    return Err("导出帧流在会话结束时未读完".into());
                }
                return Err(format!("读取导出帧流失败: {err}"));
            }
        }
    }
    Ok(true)
}

/// 支持取消标志的 `read_exact`：超时后检查 `cancel_flag` 并继续读取剩余字节。
/// 返回 `Ok(true)` 表示读满 `buf`，`Ok(false)` 表示在读取 0 字节前遇到正常 EOF。
fn read_exact_cancellable(
    stream: &mut impl Read,
    buf: &mut [u8],
    cancel_flag: &AtomicBool,
) -> Result<bool, String> {
    read_exact_stoppable(stream, buf, cancel_flag, None)
}

fn write_all_cancellable(
    stream: &mut impl Write,
    buf: &[u8],
    cancel_flag: &AtomicBool,
    finish_flag: &AtomicBool,
) -> Result<(), String> {
    let mut offset = 0usize;
    while offset < buf.len() {
        if cancel_flag.load(Ordering::Acquire) {
            return Err("导出已取消".into());
        }
        if finish_flag.load(Ordering::Acquire) {
            return Ok(());
        }
        match stream.write(&buf[offset..]) {
            Ok(0) => return Err("导出源帧连接提前断开".into()),
            Ok(n) => offset += n,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(err) => {
                if cancel_flag.load(Ordering::Acquire) || finish_flag.load(Ordering::Acquire) {
                    return Err("导出已取消".into());
                }
                return Err(format!("写入导出源帧流失败: {err}"));
            }
        }
    }
    Ok(())
}

struct ParsedHttpHead {
    method: String,
    path: String,
    content_length: usize,
    auth_token: Option<String>,
    frame_index: Option<u64>,
    keep_alive: bool,
}

fn parse_http_head(raw: &[u8]) -> Result<ParsedHttpHead, String> {
    let text = std::str::from_utf8(raw).map_err(|_| "HTTP 请求头包含无效 UTF-8".to_string())?;
    let mut lines = text.split("\r\n");
    let request_line = lines.next().ok_or_else(|| "缺少 HTTP 请求行".to_string())?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "HTTP 请求行格式无效".to_string())?
        .to_string();
    let path = parts
        .next()
        .ok_or_else(|| "HTTP 请求行缺少路径".to_string())?
        .to_string();

    let mut content_length = 0usize;
    let mut auth_token = None;
    let mut frame_index = None;
    let mut keep_alive = !request_line.ends_with("HTTP/1.0");

    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let trimmed = value.trim();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = trimmed
                    .parse::<usize>()
                    .map_err(|_| "HTTP Content-Length 无效".to_string())?;
            } else if name.eq_ignore_ascii_case("x-auth-token") {
                auth_token = Some(trimmed.to_string());
            } else if name.eq_ignore_ascii_case("x-frame-index") {
                frame_index = Some(
                    trimmed
                        .parse::<u64>()
                        .map_err(|_| "HTTP X-Frame-Index 无效".to_string())?,
                );
            } else if name.eq_ignore_ascii_case("connection") {
                keep_alive = !trimmed.eq_ignore_ascii_case("close");
            }
        }
    }

    Ok(ParsedHttpHead {
        method,
        path,
        content_length,
        auth_token,
        frame_index,
        keep_alive,
    })
}

fn read_http_head_cancellable(
    stream: &mut impl Read,
    pending: &mut Vec<u8>,
    cancel_flag: &AtomicBool,
    finish_flag: &AtomicBool,
) -> Result<Option<ParsedHttpHead>, String> {
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(pos) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = parse_http_head(&pending[..pos])?;
            pending.drain(..pos + 4);
            return Ok(Some(head));
        }
        if pending.len() >= MAX_HTTP_HEADER_BYTES {
            return Err("HTTP 请求头超出大小限制".into());
        }
        if cancel_flag.load(Ordering::Acquire) {
            return Err("导出已取消".into());
        }
        match stream.read(&mut chunk) {
            Ok(0) => {
                if pending.is_empty() {
                    return Ok(None);
                }
                return Err("导出 HTTP 连接提前断开".into());
            }
            Ok(n) => pending.extend_from_slice(&chunk[..n]),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                if pending.is_empty() && finish_flag.load(Ordering::Acquire) {
                    return Ok(None);
                }
                continue;
            }
            Err(err) => {
                if cancel_flag.load(Ordering::Acquire) {
                    return Err("导出已取消".into());
                }
                if pending.is_empty()
                    && (finish_flag.load(Ordering::Acquire)
                        || matches!(
                            err.kind(),
                            std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::ConnectionAborted
                                | std::io::ErrorKind::BrokenPipe
                        ))
                {
                    return Ok(None);
                }
                return Err(format!("读取导出 HTTP 请求失败: {err}"));
            }
        }
    }
}

fn write_http_response(stream: &mut impl Write, status: &str, keep_alive: bool) {
    let conn = if keep_alive { "keep-alive" } else { "close" };
    let resp =
        format!("HTTP/1.1 {status}\r\n{CORS_HEADERS}Content-Length: 0\r\nConnection: {conn}\r\n\r\n");
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn write_source_stream_head(stream: &mut impl Write, content_length: u64) -> std::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 200 OK\r\n{CORS_HEADERS}Content-Type: application/octet-stream\r\nContent-Length: {content_length}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(resp.as_bytes())
}

fn kill_child_nowait(slot: &Mutex<Option<Child>>) -> Option<Child> {
    let mut child = slot.lock().take()?;
    let _ = child.kill();
    Some(child)
}

fn terminate_child_slot(slot: &Mutex<Option<Child>>) {
    if let Some(mut child) = kill_child_nowait(slot) {
        let _ = child.wait();
    }
}

fn remove_temp_file_with_retry(path: &Path) {
    for _ in 0..10 {
        match std::fs::remove_file(path) {
            Ok(()) => return,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => thread::sleep(Duration::from_millis(20)),
        }
    }
    let _ = std::fs::remove_file(path);
}

#[derive(Clone)]
struct SharedExportContext {
    ffmpeg_bin: PathBuf,
    source_video: PathBuf,
    decode_width: u32,
    decode_height: u32,
    fps: u32,
    frame_bytes: usize,
    reorder_window: u64,
    total_frames: u64,
    decode_segments: Arc<Vec<DecodeSegment>>,
    expected_token: Arc<Vec<u8>>,
    cancel_flag: Arc<AtomicBool>,
    finish_flag: Arc<AtomicBool>,
    done_flag: Arc<AtomicBool>,
    source_stream_claimed: Arc<AtomicBool>,
    next_expected_frame: Arc<AtomicU64>,
    implicit_frame_seq: Arc<AtomicU64>,
    error_slot: Arc<Mutex<Option<String>>>,
    decoder_child: Arc<Mutex<Option<Child>>>,
    pool_rx: crossbeam_channel::Receiver<Vec<u8>>,
    pool_tx: Sender<Vec<u8>>,
}

impl SharedExportContext {
    fn record_error(&self, message: String) {
        let mut guard = self.error_slot.lock();
        if guard.is_none() {
            *guard = Some(message);
        }
        self.cancel_flag.store(true, Ordering::Release);
    }

    fn take_pool_buffer(&self) -> Result<Vec<u8>, String> {
        loop {
            if self.cancel_flag.load(Ordering::Acquire) {
                return Err("导出已取消".into());
            }
            match self.pool_rx.recv_timeout(CHANNEL_POLL_TIMEOUT) {
                Ok(buf) => return Ok(buf),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err("导出缓冲池已关闭".into()),
            }
        }
    }

    fn send_frame_cancellable(
        &self,
        frame_tx: &Sender<(u64, Vec<u8>)>,
        index: u64,
        mut buf: Vec<u8>,
    ) -> Result<(), String> {
        loop {
            if self.cancel_flag.load(Ordering::Acquire) {
                let _ = self.pool_tx.try_send(buf);
                return Err("导出已取消".into());
            }
            match frame_tx.send_timeout((index, buf), CHANNEL_POLL_TIMEOUT) {
                Ok(()) => return Ok(()),
                Err(SendTimeoutError::Timeout((_, returned))) => {
                    buf = returned;
                }
                Err(SendTimeoutError::Disconnected((_, returned))) => {
                    let _ = self.pool_tx.try_send(returned);
                    return Err("导出编码通道已关闭".into());
                }
            }
        }
    }
}

fn serve_source_stream(stream: &mut TcpStream, ctx: &SharedExportContext) -> Result<(), String> {
    if ctx
        .source_stream_claimed
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        write_http_response(stream, "409 Conflict", false);
        return Ok(());
    }

    let decode_frame_bytes = (ctx.decode_width as usize)
        .saturating_mul(ctx.decode_height as usize)
        .saturating_mul(4);
    let total_bytes = (decode_frame_bytes as u64).saturating_mul(ctx.total_frames);
    write_source_stream_head(stream, total_bytes)
        .map_err(|err| format!("发送导出源帧响应头失败: {err}"))?;

    // 仅分配单个源帧缓冲，FFmpeg 正常在帧边界（offset == 0）遇到 EOF 时 `frame_buf` 仍保留上一完整帧。
    let mut frame_buf = vec![0u8; decode_frame_bytes];

    for segment in ctx.decode_segments.iter() {
        if ctx.cancel_flag.load(Ordering::Acquire) {
            return Err("导出已取消".into());
        }
        if ctx.finish_flag.load(Ordering::Acquire) {
            return Ok(());
        }

        let args = build_decode_ffmpeg_args(
            &ctx.source_video,
            segment,
            ctx.fps,
            ctx.decode_width,
            ctx.decode_height,
        );
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut child = spawn_media_command(
            &ctx.ffmpeg_bin,
            &arg_refs,
            Stdio::null(),
            Stdio::piped(),
            Stdio::null(),
        )
        .map_err(|err| format!("启动导出解码 FFmpeg 子进程失败: {err}"))?;

        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("无法获取导出解码 FFmpeg stdout 句柄".into());
        };

        // 在互斥锁内二次检查 cancel_flag 与 finish_flag，消除与 cancel_session / finish_session 的启停竞态。
        {
            let mut guard = ctx.decoder_child.lock();
            if ctx.cancel_flag.load(Ordering::Acquire) || ctx.finish_flag.load(Ordering::Acquire) {
                drop(stdout);
                let _ = child.kill();
                let _ = child.wait();
                return if ctx.cancel_flag.load(Ordering::Acquire) {
                    Err("导出已取消".into())
                } else {
                    Ok(())
                };
            }
            if let Some(mut prev) = guard.replace(child) {
                let _ = prev.kill();
                let _ = prev.wait();
            }
        }

        let mut produced = 0u64;
        let mut hit_eof = false;
        while produced < segment.frame_count {
            if ctx.cancel_flag.load(Ordering::Acquire) {
                drop(stdout);
                terminate_child_slot(&ctx.decoder_child);
                return Err("导出已取消".into());
            }
            if ctx.finish_flag.load(Ordering::Acquire) {
                drop(stdout);
                terminate_child_slot(&ctx.decoder_child);
                return Ok(());
            }

            if !hit_eof {
                let mut offset = 0usize;
                while offset < decode_frame_bytes {
                    match stdout.read(&mut frame_buf[offset..]) {
                        Ok(0) => {
                            if offset > 0 {
                                frame_buf[offset..].fill(0);
                            }
                            hit_eof = true;
                            break;
                        }
                        Ok(n) => offset += n,
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(err) => {
                            drop(stdout);
                            terminate_child_slot(&ctx.decoder_child);
                            if ctx.cancel_flag.load(Ordering::Acquire)
                                || ctx.finish_flag.load(Ordering::Acquire)
                            {
                                return Err("导出已取消".into());
                            }
                            return Err(format!("读取导出解码帧失败: {err}"));
                        }
                    }
                }
            }

            if let Err(err) =
                write_all_cancellable(stream, &frame_buf, &ctx.cancel_flag, &ctx.finish_flag)
            {
                drop(stdout);
                terminate_child_slot(&ctx.decoder_child);
                return Err(err);
            }
            produced += 1;
        }

        drop(stdout);
        terminate_child_slot(&ctx.decoder_child);
    }

    let _ = stream.flush();
    Ok(())
}

fn handle_client_connection(
    mut stream: TcpStream,
    ctx: SharedExportContext,
    frame_tx: Sender<(u64, Vec<u8>)>,
) {
    let mut prefix = [0u8; 4];
    match read_exact_stoppable(
        &mut stream,
        &mut prefix,
        &ctx.cancel_flag,
        Some(&ctx.finish_flag),
    ) {
        Ok(true) => {}
        Ok(false) | Err(_) => return,
    }

    let is_http = &prefix == b"POST" || &prefix == b"OPTI" || &prefix == b"GET ";
    if is_http {
        let mut pending = prefix.to_vec();
        let mut authenticated = false;
        loop {
            if ctx.cancel_flag.load(Ordering::Acquire)
                || ctx.finish_flag.load(Ordering::Acquire)
                || ctx.done_flag.load(Ordering::Acquire)
            {
                break;
            }
            let head = match read_http_head_cancellable(
                &mut stream,
                &mut pending,
                &ctx.cancel_flag,
                &ctx.finish_flag,
            ) {
                Ok(Some(h)) => h,
                Ok(None) => break,
                Err(err) => {
                    if err == "HTTP 请求头超出大小限制" {
                        write_http_response(&mut stream, "431 Request Header Fields Too Large", false);
                        break;
                    }
                    if !authenticated {
                        if !ctx.cancel_flag.load(Ordering::Acquire)
                            && !ctx.finish_flag.load(Ordering::Acquire)
                        {
                            write_http_response(&mut stream, "400 Bad Request", false);
                        }
                        break;
                    }
                    if !ctx.cancel_flag.load(Ordering::Acquire)
                        && !ctx.finish_flag.load(Ordering::Acquire)
                    {
                        ctx.record_error(err);
                    }
                    break;
                }
            };

            if ctx.cancel_flag.load(Ordering::Acquire)
                || ctx.finish_flag.load(Ordering::Acquire)
                || ctx.done_flag.load(Ordering::Acquire)
            {
                write_http_response(&mut stream, "410 Gone", false);
                break;
            }

            if head.method == "OPTIONS" {
                write_http_response(&mut stream, "204 No Content", head.keep_alive);
                if !head.keep_alive {
                    break;
                }
                continue;
            }

            let token_valid = head
                .auth_token
                .as_deref()
                .is_some_and(|t| constant_time_eq(t.as_bytes(), &ctx.expected_token));

            if head.method == "GET" && head.path == "/source-stream" {
                if !token_valid {
                    write_http_response(&mut stream, "403 Forbidden", false);
                    break;
                }
                if let Err(err) = serve_source_stream(&mut stream, &ctx) {
                    if !ctx.cancel_flag.load(Ordering::Acquire)
                        && !ctx.finish_flag.load(Ordering::Acquire)
                    {
                        ctx.record_error(err);
                    }
                }
                break;
            }

            if head.method != "POST" {
                write_http_response(&mut stream, "405 Method Not Allowed", false);
                break;
            }
            if head.path != "/frame" {
                write_http_response(&mut stream, "404 Not Found", false);
                break;
            }
            if !token_valid {
                write_http_response(&mut stream, "403 Forbidden", false);
                break;
            }
            authenticated = true;
            if head.content_length != ctx.frame_bytes {
                write_http_response(&mut stream, "400 Bad Request", false);
                ctx.record_error(format!(
                    "导出帧字节数不匹配: 期望 {}，实际 {}",
                    ctx.frame_bytes, head.content_length
                ));
                break;
            }

            let frame_index = match head.frame_index {
                Some(idx) => idx,
                None => ctx.implicit_frame_seq.fetch_add(1, Ordering::Relaxed),
            };
            let next_expected = ctx.next_expected_frame.load(Ordering::Acquire);
            if !is_frame_index_in_window(
                frame_index,
                next_expected,
                ctx.total_frames,
                ctx.reorder_window,
            ) {
                write_http_response(&mut stream, "400 Bad Request", false);
                break;
            }

            let mut frame_buf = match ctx.take_pool_buffer() {
                Ok(buf) => buf,
                Err(_) => break,
            };

            let buffered = pending.len().min(ctx.frame_bytes);
            if buffered > 0 {
                frame_buf[..buffered].copy_from_slice(&pending[..buffered]);
                pending.drain(..buffered);
            }
            if buffered < ctx.frame_bytes {
                match read_exact_stoppable(
                    &mut stream,
                    &mut frame_buf[buffered..],
                    &ctx.cancel_flag,
                    Some(&ctx.finish_flag),
                ) {
                    Ok(true) => {}
                    Ok(false) => {
                        let _ = ctx.pool_tx.try_send(frame_buf);
                        if !ctx.finish_flag.load(Ordering::Acquire) {
                            ctx.record_error("导出帧流意外提前断开".into());
                        }
                        break;
                    }
                    Err(err) => {
                        let _ = ctx.pool_tx.try_send(frame_buf);
                        if !ctx.cancel_flag.load(Ordering::Acquire)
                            && !ctx.finish_flag.load(Ordering::Acquire)
                        {
                            ctx.record_error(err);
                        }
                        break;
                    }
                }
            }

            if let Err(err) = ctx.send_frame_cancellable(&frame_tx, frame_index, frame_buf) {
                if !ctx.cancel_flag.load(Ordering::Acquire) {
                    write_http_response(&mut stream, "500 Internal Server Error", false);
                    ctx.record_error(err);
                }
                break;
            }

            write_http_response(&mut stream, "200 OK", head.keep_alive);
            if !head.keep_alive || ctx.finish_flag.load(Ordering::Acquire) {
                break;
            }
        }
        return;
    }

    // Legacy raw TCP binary stream: 32-byte authToken + raw RGBA frames.
    let mut token_buf = [0u8; AUTH_TOKEN_LEN];
    token_buf[..4].copy_from_slice(&prefix);
    match read_exact_cancellable(&mut stream, &mut token_buf[4..], &ctx.cancel_flag) {
        Ok(true) => {}
        Ok(false) | Err(_) => return,
    }
    if !constant_time_eq(token_buf.as_slice(), ctx.expected_token.as_slice()) {
        return;
    }

    loop {
        if ctx.cancel_flag.load(Ordering::Acquire) || ctx.done_flag.load(Ordering::Acquire) {
            break;
        }
        let mut frame_buf = match ctx.take_pool_buffer() {
            Ok(buf) => buf,
            Err(_) => break,
        };
        match read_exact_cancellable(&mut stream, &mut frame_buf, &ctx.cancel_flag) {
            Ok(true) => {}
            Ok(false) => {
                let _ = ctx.pool_tx.try_send(frame_buf);
                break;
            }
            Err(err) => {
                let _ = ctx.pool_tx.try_send(frame_buf);
                if !ctx.cancel_flag.load(Ordering::Acquire) {
                    ctx.record_error(err);
                }
                break;
            }
        }
        let frame_index = ctx.implicit_frame_seq.fetch_add(1, Ordering::Relaxed);
        if frame_index >= ctx.total_frames {
            let _ = ctx.pool_tx.try_send(frame_buf);
            break;
        }
        if let Err(err) = ctx.send_frame_cancellable(&frame_tx, frame_index, frame_buf) {
            if !ctx.cancel_flag.load(Ordering::Acquire) {
                ctx.record_error(err);
            }
            break;
        }
        let _ = stream.write_all(&[0x01]);
    }
}

fn spawn_stderr_drain(mut stderr: std::process::ChildStderr) -> JoinHandle<String> {
    const MAX_CAPTURE_BYTES: usize = 64 * 1024;
    thread::spawn(move || {
        let mut captured = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match stderr.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if captured.len() < MAX_CAPTURE_BYTES {
                        let remain = MAX_CAPTURE_BYTES - captured.len();
                        captured.extend_from_slice(&buf[..n.min(remain)]);
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&captured).trim().to_string()
    })
}

fn wait_child_cancellable(
    mut child: Child,
    cancel_flag: &AtomicBool,
    temp_path: &Path,
    stderr_thread: Option<JoinHandle<String>>,
    label: &str,
) -> Result<(), AppError> {
    let status = loop {
        if cancel_flag.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = stderr_thread {
                let _ = h.join();
            }
            let _ = std::fs::remove_file(temp_path);
            return Err(AppError {
                code: AppErrorCode::ExportCancelled,
                message: "导出已取消".into(),
                detail: None,
            });
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(h) = stderr_thread {
                    let _ = h.join();
                }
                remove_temp_file_with_retry(temp_path);
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: format!("等待{label} FFmpeg 进程退出失败"),
                    detail: Some(err.to_string()),
                });
            }
        }
    };
    let stderr_text = stderr_thread
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if cancel_flag.load(Ordering::Acquire) {
        remove_temp_file_with_retry(temp_path);
        return Err(AppError {
            code: AppErrorCode::ExportCancelled,
            message: "导出已取消".into(),
            detail: None,
        });
    }
    if !status.success() {
        remove_temp_file_with_retry(temp_path);
        return Err(AppError {
            code: AppErrorCode::EncoderInitFailed,
            message: format!("{label}异常退出（退出码 {:?}）", status.code()),
            detail: if stderr_text.is_empty() {
                None
            } else {
                Some(stderr_text)
            },
        });
    }
    Ok(())
}

struct ActiveExportSession {
    export_id: String,
    port: u16,
    is_audio_only: bool,
    is_gif: bool,
    is_native_gpu: bool,
    total_frames: u64,
    ffmpeg_bin: PathBuf,
    output_path: PathBuf,
    temp_path: PathBuf,
    gif_stage_mp4_path: Option<PathBuf>,
    gif_palette_path: Option<PathBuf>,
    emitter: Option<ProgressEmitter>,
    cancel_flag: Arc<AtomicBool>,
    finish_flag: Arc<AtomicBool>,
    error_slot: Arc<Mutex<Option<String>>>,
    active_streams: Arc<Mutex<HashMap<u64, TcpStream>>>,
    encoder_child: Arc<Mutex<Option<Child>>>,
    decoder_child: Arc<Mutex<Option<Child>>>,
    conn_handles: Arc<Mutex<Vec<JoinHandle<()>>>>,
    native_threads: Vec<JoinHandle<()>>,
    accept_thread: Option<JoinHandle<()>>,
    writer_thread: Option<JoinHandle<Result<u64, String>>>,
    stderr_thread: Option<JoinHandle<String>>,
}

impl ActiveExportSession {
    fn wake_listener(&self) {
        if self.port != 0 {
            let _ = TcpStream::connect(("127.0.0.1", self.port));
        }
    }

    fn shutdown_all_streams(&self) {
        let streams = std::mem::take(&mut *self.active_streams.lock());
        for (_, stream) in streams {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn join_all_connections(&self) {
        let handles = std::mem::take(&mut *self.conn_handles.lock());
        for handle in handles {
            let _ = handle.join();
        }
    }

    fn terminate_decoder(&self) {
        terminate_child_slot(&self.decoder_child);
    }

    fn terminate_encoder(&self) {
        terminate_child_slot(&self.encoder_child);
    }
}

#[allow(dead_code)] // 保留供单测核验单编码器选择行为
fn select_video_encoder_from_report(
    report: &crate::commands::export_cmd::HardwareEncoderReport,
    format: ExportFormat,
) -> Result<String, AppError> {
    build_export_encoder_fallback_chain(report, format)
        .map(|chain| chain.into_iter().next().unwrap_or_default())
}

/// 构造导出期编码器优先级回退链：
/// - `Mp4H264`：按探测结果排序去重，并在末尾保底 `libx264`；
/// - `Mp4Hevc`：按探测结果排序去重（末尾为 `libx265` 时自动携带 `-tag:v hvc1`），为空则返回 `EncoderInitFailed`；
/// - `M4aAudio`：固定返回 `["aac"]`。
pub fn build_export_encoder_fallback_chain(
    report: &crate::commands::export_cmd::HardwareEncoderReport,
    format: ExportFormat,
) -> Result<Vec<String>, AppError> {
    let mut chain = Vec::new();
    let push_unique = |chain: &mut Vec<String>, name: &str| {
        let trimmed = name.trim();
        if !trimmed.is_empty() && !chain.iter().any(|item| item == trimmed) {
            chain.push(trimmed.to_string());
        }
    };
    match format {
        ExportFormat::Mp4H264 | ExportFormat::Gif => {
            push_unique(&mut chain, &report.preferred_h264);
            for item in &report.h264 {
                push_unique(&mut chain, item);
            }
            if chain.is_empty() {
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "未检测到任何可用的 H.264 视频编码器".into(),
                    detail: None,
                });
            }
            push_unique(&mut chain, "libx264");
            Ok(chain)
        }
        ExportFormat::Mp4Hevc => {
            push_unique(&mut chain, &report.preferred_hevc);
            for item in &report.hevc {
                push_unique(&mut chain, item);
            }
            if chain.is_empty() {
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "未检测到任何可用的 HEVC 视频编码器，请改用 MP4 · H.264".into(),
                    detail: None,
                });
            }
            Ok(chain)
        }
        ExportFormat::M4aAudio => Ok(vec!["aac".to_string()]),
    }
}

fn select_video_encoder_chain(
    probe_cache: &EncoderProbeCache,
    format: ExportFormat,
) -> Result<Vec<String>, AppError> {
    let report = probe_cache.get_or_probe(false)?;
    build_export_encoder_fallback_chain(&report, format)
}

trait ExportEncoderSink {
    fn encoder_name(&self) -> &str;
    fn write_frame(&mut self, frame_bytes: &[u8]) -> Result<(), String>;
    fn flush_and_close(&mut self);
    fn abort_and_cleanup(&mut self);
}

struct FfmpegExportSink {
    encoder_name: String,
    stdin: Option<std::process::ChildStdin>,
    child_slot: Arc<Mutex<Option<Child>>>,
    temp_path: PathBuf,
}

impl FfmpegExportSink {
    fn spawn_with_args(
        ffmpeg_bin: &Path,
        args: &[String],
        encoder: &str,
        temp_path: &Path,
        child_slot: Arc<Mutex<Option<Child>>>,
    ) -> Result<Self, String> {
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut child = spawn_media_command(
            ffmpeg_bin,
            &arg_refs,
            Stdio::piped(),
            Stdio::null(),
            Stdio::null(),
        )?;
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            remove_temp_file_with_retry(temp_path);
            return Err(format!("无法获取导出 FFmpeg stdin 句柄 ({encoder})"));
        };
        if let Some(mut prev) = child_slot.lock().replace(child) {
            let _ = prev.kill();
            let _ = prev.wait();
        }
        Ok(Self {
            encoder_name: encoder.to_string(),
            stdin: Some(stdin),
            child_slot,
            temp_path: temp_path.to_path_buf(),
        })
    }

    fn spawn(
        ffmpeg_bin: &Path,
        width: u32,
        height: u32,
        fps: u32,
        encoder: &str,
        audio_plan: Option<&AudioFilterPlan>,
        temp_path: &Path,
        child_slot: Arc<Mutex<Option<Child>>>,
    ) -> Result<Self, String> {
        let args =
            build_export_ffmpeg_args(width, height, fps, encoder, audio_plan, temp_path);
        Self::spawn_with_args(ffmpeg_bin, &args, encoder, temp_path, child_slot)
    }

    fn spawn_nv12(
        ffmpeg_bin: &Path,
        width: u32,
        height: u32,
        fps: u32,
        encoder: &str,
        audio_plan: Option<&AudioFilterPlan>,
        temp_path: &Path,
        child_slot: Arc<Mutex<Option<Child>>>,
    ) -> Result<Self, String> {
        let args =
            build_export_nv12_ffmpeg_args(width, height, fps, encoder, audio_plan, temp_path);
        Self::spawn_with_args(ffmpeg_bin, &args, encoder, temp_path, child_slot)
    }

    fn check_child_exited(&self) -> Option<String> {
        let mut guard = self.child_slot.lock();
        let child = guard.as_mut()?;
        match child.try_wait() {
            Ok(Some(status)) if !status.success() => Some(format!(
                "导出 FFmpeg 编码器提前异常退出 ({}): {:?}",
                self.encoder_name,
                status.code()
            )),
            Ok(Some(_)) => Some(format!(
                "导出 FFmpeg 编码器提前结束 ({})",
                self.encoder_name
            )),
            Err(err) => Some(format!(
                "查询导出 FFmpeg 状态失败 ({}): {err}",
                self.encoder_name
            )),
            Ok(None) => None,
        }
    }
}

impl ExportEncoderSink for FfmpegExportSink {
    fn encoder_name(&self) -> &str {
        &self.encoder_name
    }

    fn write_frame(&mut self, frame_bytes: &[u8]) -> Result<(), String> {
        if let Some(err) = self.check_child_exited() {
            return Err(err);
        }
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| format!("导出 FFmpeg stdin 不可用 ({})", self.encoder_name))?;
        stdin
            .write_all(frame_bytes)
            .map_err(|err| format!("写入导出 FFmpeg stdin 失败 ({}): {err}", self.encoder_name))?;
        if let Some(err) = self.check_child_exited() {
            return Err(err);
        }
        Ok(())
    }

    fn flush_and_close(&mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = stdin.flush();
        }
    }

    fn abort_and_cleanup(&mut self) {
        self.stdin.take();
        terminate_child_slot(&self.child_slot);
        remove_temp_file_with_retry(&self.temp_path);
    }
}

/// 导出端前 5 帧有界缓存与透明回退控制器：
/// - 仅缓存前 5 帧（`encoded_frames < 5`），第 5 帧成功后立即释放内存防止 4K 导出内存膨胀；
/// - 前 5 帧内硬编失败且未取消时，终止旧子进程并清理 `.part.mp4`，沿回退链拉起下一编码器重放缓存帧；
/// - 超过前 5 帧或用户主动取消时绝不触发重跑。
struct ExportEarlyFallbackFeeder<F> {
    fallback_chain: Vec<String>,
    encoder_idx: usize,
    active_sink: Option<Box<dyn ExportEncoderSink>>,
    early_cache: Vec<Vec<u8>>,
    encoded_frames: u64,
    spawn_fn: F,
}

impl<F> ExportEarlyFallbackFeeder<F>
where
    F: FnMut(&str) -> Result<Box<dyn ExportEncoderSink>, String>,
{
    fn new(
        fallback_chain: Vec<String>,
        encoder_idx: usize,
        initial_sink: Box<dyn ExportEncoderSink>,
        spawn_fn: F,
    ) -> Self {
        Self {
            fallback_chain,
            encoder_idx,
            active_sink: Some(initial_sink),
            early_cache: Vec::with_capacity(EARLY_EXPORT_FALLBACK_FRAME_LIMIT as usize),
            encoded_frames: 0,
            spawn_fn,
        }
    }

    fn active_encoder(&self) -> &str {
        self.active_sink
            .as_deref()
            .map(ExportEncoderSink::encoder_name)
            .unwrap_or("none")
    }

    #[cfg(test)]
    fn early_cache_len(&self) -> usize {
        self.early_cache.len()
    }

    /// 写入一帧；返回值 `Ok(true)` 表示触发了编码器回退切换，`Ok(false)` 表示未切换。
    fn write_frame(
        &mut self,
        frame_bytes: &[u8],
        cancel_flag: &AtomicBool,
    ) -> Result<bool, String> {
        if cancel_flag.load(Ordering::Acquire) {
            return Err("导出已取消".into());
        }

        let write_res = match self.active_sink.as_mut() {
            Some(sink) => sink.write_frame(frame_bytes),
            None => Err("导出编码器实例不可用".into()),
        };

        if write_res.is_ok() {
            if self.encoded_frames < EARLY_EXPORT_FALLBACK_FRAME_LIMIT {
                self.early_cache.push(frame_bytes.to_vec());
            }
            self.encoded_frames += 1;
            if self.encoded_frames >= EARLY_EXPORT_FALLBACK_FRAME_LIMIT
                && !self.early_cache.is_empty()
            {
                self.early_cache.clear();
                self.early_cache.shrink_to_fit();
            }
            return Ok(false);
        }

        let first_err = write_res.unwrap_err();
        if cancel_flag.load(Ordering::Acquire) {
            return Err("导出已取消".into());
        }

        if self.encoded_frames < EARLY_EXPORT_FALLBACK_FRAME_LIMIT {
            if let Some(mut old) = self.active_sink.take() {
                old.abort_and_cleanup();
            }
            while self.encoder_idx + 1 < self.fallback_chain.len() {
                if cancel_flag.load(Ordering::Acquire) {
                    return Err("导出已取消".into());
                }
                self.encoder_idx += 1;
                let next_name = self.fallback_chain[self.encoder_idx].clone();
                let mut candidate = match (self.spawn_fn)(&next_name) {
                    Ok(sink) => sink,
                    Err(_) => continue,
                };

                let mut replay_ok = true;
                for cached in self.early_cache.iter() {
                    if cancel_flag.load(Ordering::Acquire) {
                        candidate.abort_and_cleanup();
                        return Err("导出已取消".into());
                    }
                    if candidate.write_frame(cached).is_err() {
                        replay_ok = false;
                        break;
                    }
                }
                if replay_ok && candidate.write_frame(frame_bytes).is_err() {
                    replay_ok = false;
                }

                if replay_ok {
                    self.active_sink = Some(candidate);
                    self.early_cache.push(frame_bytes.to_vec());
                    self.encoded_frames += 1;
                    if self.encoded_frames >= EARLY_EXPORT_FALLBACK_FRAME_LIMIT {
                        self.early_cache.clear();
                        self.early_cache.shrink_to_fit();
                    }
                    return Ok(true);
                }
                candidate.abort_and_cleanup();
            }
        }

        Err(first_err)
    }

    fn flush_and_close(&mut self) {
        if let Some(sink) = self.active_sink.as_mut() {
            sink.flush_and_close();
        }
    }
}

/// 离线导出会话管理器（支持 H.264 / HEVC / 仅音频 M4A），由 Tauri `app.manage` 托管。
#[derive(Default, Clone)]
pub struct ExportManager {
    sessions: Arc<Mutex<HashMap<String, ActiveExportSession>>>,
    cancel_tokens: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
}

impl ExportManager {
    pub fn start_session(
        &self,
        app: AppHandle,
        probe_cache: &EncoderProbeCache,
        request: StartExportRequest,
    ) -> Result<StartExportResponse, AppError> {
        let emitter: ProgressEmitter = Arc::new(move |payload| {
            let _ = app.emit(EVENT_EXPORT_PROGRESS, payload);
        });
        self.start_session_with_emitter(probe_cache, request, emitter)
    }

    pub(crate) fn start_session_with_emitter(
        &self,
        probe_cache: &EncoderProbeCache,
        request: StartExportRequest,
        emitter: ProgressEmitter,
    ) -> Result<StartExportResponse, AppError> {
        validate_export_request(&request)?;

        let output_path = PathBuf::from(&request.output_path);
        let is_audio_only = request.format == ExportFormat::M4aAudio;
        let source_media = resolve_export_source_media(
            Path::new(&request.project_file_path),
            request.width,
            request.height,
            !is_audio_only,
        )?;

        let ffmpeg_bin = resolve_media_binary("ffmpeg")?;
        let temp_path = build_temp_export_path(&output_path, request.format);

        if is_audio_only {
            let Some(audio_plan) = build_audio_filter_plan(
                0,
                source_media.system_audio_path.as_deref(),
                source_media.mic_audio_path.as_deref(),
                &request.clips,
                &request.audio_mix,
            ) else {
                return Err(AppError {
                    code: AppErrorCode::InvalidStateTransition,
                    message: "当前工程不包含系统音或麦克风音轨，无法导出仅音频 M4A".into(),
                    detail: None,
                });
            };
            check_output_file_writable(&output_path)?;

            let args = build_m4a_export_ffmpeg_args(&audio_plan, &temp_path);
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let mut child = spawn_media_command(
                &ffmpeg_bin,
                &arg_refs,
                Stdio::null(),
                Stdio::null(),
                Stdio::piped(),
            )
            .map_err(|err| AppError {
                code: AppErrorCode::EncoderInitFailed,
                message: "启动 M4A 音频导出 FFmpeg 子进程失败".into(),
                detail: Some(err),
            })?;
            let stderr_thread = child.stderr.take().map(spawn_stderr_drain);

            let seq = EXPORT_SEQ.fetch_add(1, Ordering::Relaxed);
            let export_id = format!("exp-{seq}");
            let cancel_flag = Arc::new(AtomicBool::new(false));
            self.cancel_tokens
                .lock()
                .insert(export_id.clone(), cancel_flag.clone());
            self.sessions.lock().insert(
                export_id.clone(),
                ActiveExportSession {
                    export_id: export_id.clone(),
                    port: 0,
                    is_audio_only: true,
                    is_gif: false,
                    is_native_gpu: false,
                    total_frames: 0,
                    ffmpeg_bin,
                    output_path,
                    temp_path,
                    gif_stage_mp4_path: None,
                    gif_palette_path: None,
                    emitter: None,
                    cancel_flag,
                    finish_flag: Arc::new(AtomicBool::new(false)),
                    error_slot: Arc::new(Mutex::new(None)),
                    active_streams: Arc::new(Mutex::new(HashMap::new())),
                    encoder_child: Arc::new(Mutex::new(Some(child))),
                    decoder_child: Arc::new(Mutex::new(None)),
                    conn_handles: Arc::new(Mutex::new(Vec::new())),
                    native_threads: Vec::new(),
                    accept_thread: None,
                    writer_thread: None,
                    stderr_thread,
                },
            );

            return Ok(StartExportResponse {
                export_id,
                frame_stream_port: 0,
                auth_token: String::new(),
                selected_encoder: "aac".to_string(),
                decode_width: 0,
                decode_height: 0,
            });
        }

        check_output_file_writable(&output_path)?;

        if request.use_native_gpu.unwrap_or(false) {
            return self.start_native_gpu_session(
                probe_cache,
                request,
                source_media,
                ffmpeg_bin,
                output_path,
                temp_path,
                emitter,
            );
        }

        let is_gif = request.format == ExportFormat::Gif;
        let gif_stage_mp4_path = is_gif.then(|| build_gif_stage_mp4_path(&output_path));
        let gif_palette_path = is_gif.then(|| build_gif_palette_path(&output_path));
        let stage_output_path = gif_stage_mp4_path
            .clone()
            .unwrap_or_else(|| temp_path.clone());

        let decode_segments = Arc::new(plan_clip_decode_segments(
            &request.clips,
            request.fps,
            request.total_frames,
        ));
        let fallback_chain = select_video_encoder_chain(probe_cache, request.format)?;
        let audio_plan = if is_gif {
            None
        } else {
            build_audio_filter_plan(
                1,
                source_media.system_audio_path.as_deref(),
                source_media.mic_audio_path.as_deref(),
                &request.clips,
                &request.audio_mix,
            )
        };

        let encoder_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let mut initial_sink: Option<FfmpegExportSink> = None;
        let mut initial_encoder_idx = 0usize;
        let mut last_spawn_err = None;
        for (idx, candidate) in fallback_chain.iter().enumerate() {
            match FfmpegExportSink::spawn(
                &ffmpeg_bin,
                request.width,
                request.height,
                request.fps,
                candidate,
                audio_plan.as_ref(),
                &stage_output_path,
                encoder_child.clone(),
            ) {
                Ok(sink) => {
                    initial_sink = Some(sink);
                    initial_encoder_idx = idx;
                    break;
                }
                Err(err) => last_spawn_err = Some(err),
            }
        }
        let Some(mut initial_sink) = initial_sink else {
            return Err(AppError {
                code: AppErrorCode::EncoderInitFailed,
                message: "启动导出 FFmpeg 子进程失败".into(),
                detail: last_spawn_err,
            });
        };
        let selected_encoder = initial_sink.encoder_name().to_string();

        let listener = match TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(err) => {
                initial_sink.abort_and_cleanup();
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法绑定本地导出帧流端口".into(),
                    detail: Some(err.to_string()),
                });
            }
        };
        let port = match listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(err) => {
                initial_sink.abort_and_cleanup();
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法读取导出帧流监听端口".into(),
                    detail: Some(err.to_string()),
                });
            }
        };
        if let Err(err) = listener.set_nonblocking(true) {
            initial_sink.abort_and_cleanup();
            return Err(AppError {
                code: AppErrorCode::EncoderInitFailed,
                message: "无法设置导出帧流非阻塞模式".into(),
                detail: Some(err.to_string()),
            });
        }

        let seq = EXPORT_SEQ.fetch_add(1, Ordering::Relaxed);
        let export_id = format!("exp-{seq}");
        let auth_token = generate_auth_token(seq);
        let frame_bytes = (request.width as usize)
            .saturating_mul(request.height as usize)
            .saturating_mul(4);
        let total_frames = request.total_frames;

        let (max_in_flight, frame_pool_size, reorder_window) =
            compute_export_buffer_budget(frame_bytes);
        let (pool_tx, pool_rx) = bounded::<Vec<u8>>(frame_pool_size);
        for _ in 0..frame_pool_size {
            let _ = pool_tx.send(vec![0u8; frame_bytes]);
        }
        let (frame_tx, frame_rx) = bounded::<(u64, Vec<u8>)>(max_in_flight);

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let finish_flag = Arc::new(AtomicBool::new(false));
        let done_flag = Arc::new(AtomicBool::new(false));
        let next_expected_frame = Arc::new(AtomicU64::new(0));
        let error_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let active_streams: Arc<Mutex<HashMap<u64, TcpStream>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let decoder_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let conn_handles: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));

        let writer_cancel = cancel_flag.clone();
        let writer_done = done_flag.clone();
        let writer_next = next_expected_frame.clone();
        let writer_pool_tx = pool_tx.clone();
        let writer_error_slot = error_slot.clone();
        let writer_export_id = export_id.clone();
        let writer_ffmpeg_bin = ffmpeg_bin.clone();
        let writer_temp_path = stage_output_path.clone();
        let writer_emitter = emitter.clone();
        let writer_encoder_child = encoder_child.clone();
        let writer_audio_plan = audio_plan;
        let writer_width = request.width;
        let writer_height = request.height;
        let writer_fps = request.fps;

        let writer_thread = thread::Builder::new()
            .name(format!("xstudio-export-writer-{seq}"))
            .spawn(move || -> Result<u64, String> {
                let mut feeder = ExportEarlyFallbackFeeder::new(
                    fallback_chain,
                    initial_encoder_idx,
                    Box::new(initial_sink),
                    move |next_encoder| {
                        let sink = FfmpegExportSink::spawn(
                            &writer_ffmpeg_bin,
                            writer_width,
                            writer_height,
                            writer_fps,
                            next_encoder,
                            writer_audio_plan.as_ref(),
                            &writer_temp_path,
                            writer_encoder_child.clone(),
                        )?;
                        Ok(Box::new(sink) as Box<dyn ExportEncoderSink>)
                    },
                );
                let mut pending: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
                let mut encoded_frames = 0u64;
                let started = Instant::now();
                let mut last_progress = started;

                let mut emit_progress = |frames: u64, active_encoder: &str, force: bool| {
                    let now = Instant::now();
                    if force
                        || now.saturating_duration_since(last_progress) >= PROGRESS_INTERVAL
                        || frames == total_frames
                    {
                        last_progress = now;
                        let elapsed = now
                            .saturating_duration_since(started)
                            .as_secs_f64()
                            .max(0.001);
                        let raw_percent =
                            (frames as f64 / total_frames as f64 * 100.0).clamp(0.0, 100.0);
                        writer_emitter(ExportProgressPayload {
                            export_id: writer_export_id.clone(),
                            encoded_frames: frames,
                            total_frames,
                            percent: if is_gif {
                                raw_percent * 0.75
                            } else {
                                raw_percent
                            },
                            speed_fps: frames as f64 / elapsed,
                            active_encoder: if is_gif {
                                format!("gif ({active_encoder})")
                            } else {
                                active_encoder.to_string()
                            },
                        });
                    }
                };

                while encoded_frames < total_frames {
                    if writer_cancel.load(Ordering::Acquire) {
                        feeder.flush_and_close();
                        return Err("导出已取消".into());
                    }
                    match frame_rx.recv_timeout(CHANNEL_POLL_TIMEOUT) {
                        Ok((idx, buf)) => {
                            if idx < encoded_frames || pending.contains_key(&idx) {
                                let _ = writer_pool_tx.try_send(buf);
                                continue;
                            }
                            pending.insert(idx, buf);
                            while let Some(next_buf) = pending.remove(&encoded_frames) {
                                match feeder.write_frame(&next_buf, &writer_cancel) {
                                    Ok(switched) => {
                                        let _ = writer_pool_tx.try_send(next_buf);
                                        encoded_frames += 1;
                                        writer_next.store(encoded_frames, Ordering::Release);
                                        emit_progress(
                                            encoded_frames,
                                            feeder.active_encoder(),
                                            switched,
                                        );
                                    }
                                    Err(msg) => {
                                        let _ = writer_pool_tx.try_send(next_buf);
                                        feeder.flush_and_close();
                                        if !writer_cancel.load(Ordering::Acquire) {
                                            let mut guard = writer_error_slot.lock();
                                            if guard.is_none() {
                                                *guard = Some(msg.clone());
                                            }
                                            writer_cancel.store(true, Ordering::Release);
                                        }
                                        return Err(msg);
                                    }
                                }
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }

                writer_done.store(true, Ordering::Release);
                feeder.flush_and_close();
                if encoded_frames < total_frames && !writer_cancel.load(Ordering::Acquire) {
                    return Err(format!(
                        "导出帧数不完整: 仅收到 {encoded_frames} / {total_frames} 帧"
                    ));
                }
                Ok(encoded_frames)
            })
            .map_err(|err| {
                terminate_child_slot(&encoder_child);
                remove_temp_file_with_retry(&temp_path);
                AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法启动导出编码写入线程".into(),
                    detail: Some(err.to_string()),
                }
            })?;

        let shared_ctx = SharedExportContext {
            ffmpeg_bin: ffmpeg_bin.clone(),
            source_video: source_media.video_path,
            decode_width: source_media.decode_width,
            decode_height: source_media.decode_height,
            fps: request.fps.max(1),
            frame_bytes,
            reorder_window,
            total_frames,
            decode_segments,
            expected_token: Arc::new(auth_token.as_bytes().to_vec()),
            cancel_flag: cancel_flag.clone(),
            finish_flag: finish_flag.clone(),
            done_flag: done_flag.clone(),
            source_stream_claimed: Arc::new(AtomicBool::new(false)),
            next_expected_frame,
            implicit_frame_seq: Arc::new(AtomicU64::new(0)),
            error_slot: error_slot.clone(),
            decoder_child: decoder_child.clone(),
            pool_rx,
            pool_tx,
        };

        let accept_streams = active_streams.clone();
        let accept_handles = conn_handles.clone();
        let accept_ctx = shared_ctx;

        let accept_thread = match thread::Builder::new()
            .name(format!("xstudio-export-accept-{seq}"))
            .spawn(move || {
                let mut next_conn_id = 0u64;
                loop {
                    if accept_ctx.cancel_flag.load(Ordering::Acquire)
                        || accept_ctx.finish_flag.load(Ordering::Acquire)
                        || accept_ctx.done_flag.load(Ordering::Acquire)
                    {
                        break;
                    }
                    let (stream, _) = match listener.accept() {
                        Ok(pair) => pair,
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(10));
                            continue;
                        }
                        Err(err) => {
                            if !accept_ctx.cancel_flag.load(Ordering::Acquire)
                                && !accept_ctx.finish_flag.load(Ordering::Acquire)
                            {
                                accept_ctx.record_error(format!("等待导出帧流连接失败: {err}"));
                            }
                            break;
                        }
                    };

                    if accept_ctx.cancel_flag.load(Ordering::Acquire)
                        || accept_ctx.finish_flag.load(Ordering::Acquire)
                        || accept_ctx.done_flag.load(Ordering::Acquire)
                    {
                        let _ = stream.shutdown(Shutdown::Both);
                        break;
                    }

                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_nodelay(true);
                    let _ = stream.set_read_timeout(Some(STREAM_IO_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(STREAM_IO_TIMEOUT));

                    next_conn_id += 1;
                    let conn_id = next_conn_id;
                    if let Ok(cloned) = stream.try_clone() {
                        accept_streams.lock().insert(conn_id, cloned);
                    }

                    let conn_ctx = accept_ctx.clone();
                    let conn_tx = frame_tx.clone();
                    let conn_streams = accept_streams.clone();
                    if let Ok(handle) = thread::Builder::new()
                        .name(format!("xstudio-export-conn-{seq}-{conn_id}"))
                        .spawn(move || {
                            handle_client_connection(stream, conn_ctx, conn_tx);
                            if let Some(cloned) = conn_streams.lock().remove(&conn_id) {
                                let _ = cloned.shutdown(Shutdown::Both);
                            }
                        })
                    {
                        let mut handles = accept_handles.lock();
                        handles.retain(|h| !h.is_finished());
                        handles.push(handle);
                    } else if let Some(cloned) = accept_streams.lock().remove(&conn_id) {
                        let _ = cloned.shutdown(Shutdown::Both);
                    }
                }
                drop(frame_tx);
            }) {
            Ok(handle) => handle,
            Err(err) => {
                cancel_flag.store(true, Ordering::Release);
                terminate_child_slot(&encoder_child);
                terminate_child_slot(&decoder_child);
                let _ = writer_thread.join();
                let _ = std::fs::remove_file(&temp_path);
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法启动导出帧监听线程".into(),
                    detail: Some(err.to_string()),
                });
            }
        };

        self.cancel_tokens
            .lock()
            .insert(export_id.clone(), cancel_flag.clone());
        self.sessions.lock().insert(
            export_id.clone(),
            ActiveExportSession {
                export_id: export_id.clone(),
                port,
                is_audio_only: false,
                is_gif,
                is_native_gpu: false,
                total_frames,
                ffmpeg_bin,
                output_path,
                temp_path,
                gif_stage_mp4_path,
                gif_palette_path,
                emitter: Some(emitter),
                cancel_flag,
                finish_flag,
                error_slot,
                active_streams,
                encoder_child,
                decoder_child,
                conn_handles,
                native_threads: Vec::new(),
                accept_thread: Some(accept_thread),
                writer_thread: Some(writer_thread),
                stderr_thread: None,
            },
        );

        Ok(StartExportResponse {
            export_id,
            frame_stream_port: port,
            auth_token,
            selected_encoder: if is_gif {
                format!("gif ({selected_encoder})")
            } else {
                selected_encoder
            },
            decode_width: source_media.decode_width,
            decode_height: source_media.decode_height,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn start_native_gpu_session(
        &self,
        probe_cache: &EncoderProbeCache,
        request: StartExportRequest,
        source_media: ExportSourceMedia,
        ffmpeg_bin: PathBuf,
        output_path: PathBuf,
        temp_path: PathBuf,
        emitter: ProgressEmitter,
    ) -> Result<StartExportResponse, AppError> {
        let is_gif = request.format == ExportFormat::Gif;
        let gif_stage_mp4_path = is_gif.then(|| build_gif_stage_mp4_path(&output_path));
        let gif_palette_path = is_gif.then(|| build_gif_palette_path(&output_path));
        let stage_output_path = gif_stage_mp4_path
            .clone()
            .unwrap_or_else(|| temp_path.clone());

        let decode_segments = Arc::new(plan_clip_decode_segments(
            &request.clips,
            request.fps,
            request.total_frames,
        ));
        let fallback_chain = select_video_encoder_chain(probe_cache, request.format)?;
        let audio_plan = if is_gif {
            None
        } else {
            build_audio_filter_plan(
                1,
                source_media.system_audio_path.as_deref(),
                source_media.mic_audio_path.as_deref(),
                &request.clips,
                &request.audio_mix,
            )
        };

        let appearance = request
            .appearance
            .unwrap_or_else(|| source_media.project.appearance.clone());
        let cursor_cfg = request
            .cursor
            .unwrap_or_else(|| source_media.project.cursor.clone());
        let zooms = request
            .zooms
            .unwrap_or_else(|| source_media.project.zooms.clone());
        let pointer_engine = source_media.pointer_path.as_ref().and_then(|p| {
            let raw = std::fs::read_to_string(p).ok()?;
            let track: PointerTrackFile = serde_json::from_str(&raw).ok()?;
            Some(PointerTrackEngine::new(&track, cursor_cfg.smoothness))
        });

        let compositor = Arc::new(
            GpuExportCompositor::new(
                request.width,
                request.height,
                source_media.decode_width,
                source_media.decode_height,
                cursor_cfg.style,
            )
            .map_err(|detail| AppError {
                code: AppErrorCode::EncoderInitFailed,
                message: "初始化原生 GPU 导出合成器失败".into(),
                detail: Some(detail),
            })?,
        );

        let encoder_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let mut initial_sink: Option<FfmpegExportSink> = None;
        let mut initial_encoder_idx = 0usize;
        let mut last_spawn_err = None;
        for (idx, candidate) in fallback_chain.iter().enumerate() {
            match FfmpegExportSink::spawn_nv12(
                &ffmpeg_bin,
                request.width,
                request.height,
                request.fps,
                candidate,
                audio_plan.as_ref(),
                &stage_output_path,
                encoder_child.clone(),
            ) {
                Ok(sink) => {
                    initial_sink = Some(sink);
                    initial_encoder_idx = idx;
                    break;
                }
                Err(err) => last_spawn_err = Some(err),
            }
        }
        let Some(initial_sink) = initial_sink else {
            return Err(AppError {
                code: AppErrorCode::EncoderInitFailed,
                message: "启动导出 FFmpeg 子进程失败".into(),
                detail: last_spawn_err,
            });
        };
        let selected_encoder = initial_sink.encoder_name().to_string();

        let seq = EXPORT_SEQ.fetch_add(1, Ordering::Relaxed);
        let export_id = format!("exp-{seq}");
        let total_frames = request.total_frames;
        let decode_nv12_bytes = (source_media.decode_width as usize)
            * (source_media.decode_height as usize)
            * 3
            / 2;
        let out_nv12_bytes = compositor.nv12_frame_bytes();

        let (decode_pool_tx, decode_pool_rx) = bounded::<Vec<u8>>(4);
        for _ in 0..4 {
            let _ = decode_pool_tx.send(vec![0u8; decode_nv12_bytes]);
        }
        let (decoded_tx, decoded_rx) = bounded::<(u64, Vec<u8>)>(3);

        let (slot_pool_tx, slot_pool_rx) = bounded::<usize>(READBACK_SLOTS);
        for slot in 0..READBACK_SLOTS {
            let _ = slot_pool_tx.send(slot);
        }
        let (readback_tx, readback_rx) = bounded::<(u64, usize)>(READBACK_SLOTS);

        let (encode_pool_tx, encode_pool_rx) = bounded::<Vec<u8>>(4);
        for _ in 0..4 {
            let _ = encode_pool_tx.send(vec![0u8; out_nv12_bytes]);
        }
        let (encoded_tx, encoded_rx) = bounded::<(u64, Vec<u8>)>(3);

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let finish_flag = Arc::new(AtomicBool::new(false));
        let error_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let decoder_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let record_err = |slot: &Mutex<Option<String>>, flag: &AtomicBool, msg: String| {
            let mut guard = slot.lock();
            if guard.is_none() {
                *guard = Some(msg);
            }
            flag.store(true, Ordering::Release);
        };

        // Thread 1: Sequential NV12 decode from FFmpeg
        let dec_ffmpeg = ffmpeg_bin.clone();
        let dec_video = source_media.video_path.clone();
        let dec_segments = decode_segments;
        let dec_src_w = source_media.project.source_media.width;
        let dec_src_h = source_media.project.source_media.height;
        let dec_w = source_media.decode_width;
        let dec_h = source_media.decode_height;
        let dec_fps = request.fps.max(1);
        let dec_cancel = cancel_flag.clone();
        let dec_error = error_slot.clone();
        let dec_child_slot = decoder_child.clone();

        let decode_thread = thread::Builder::new()
            .name(format!("xstudio-export-decode-{seq}"))
            .spawn(move || {
                let mut frame_idx = 0u64;
                let mut last_frame = vec![0u8; decode_nv12_bytes];
                for segment in dec_segments.iter() {
                    if dec_cancel.load(Ordering::Acquire) {
                        break;
                    }
                    let args = build_decode_nv12_ffmpeg_args(
                        &dec_video, segment, dec_fps, dec_src_w, dec_src_h, dec_w, dec_h,
                    );
                    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
                    let mut child = match spawn_media_command(
                        &dec_ffmpeg,
                        &arg_refs,
                        Stdio::null(),
                        Stdio::piped(),
                        Stdio::null(),
                    ) {
                        Ok(c) => c,
                        Err(err) => {
                            record_err(
                                &dec_error,
                                &dec_cancel,
                                format!("启动导出解码 FFmpeg 子进程失败: {err}"),
                            );
                            break;
                        }
                    };
                    let Some(mut stdout) = child.stdout.take() else {
                        let _ = child.kill();
                        let _ = child.wait();
                        record_err(
                            &dec_error,
                            &dec_cancel,
                            "无法获取导出解码 FFmpeg stdout 句柄".into(),
                        );
                        break;
                    };
                    {
                        let mut guard = dec_child_slot.lock();
                        if dec_cancel.load(Ordering::Acquire) {
                            drop(stdout);
                            let _ = child.kill();
                            let _ = child.wait();
                            break;
                        }
                        if let Some(mut prev) = guard.replace(child) {
                            let _ = prev.kill();
                            let _ = prev.wait();
                        }
                    }

                    let mut produced = 0u64;
                    let mut hit_eof = false;
                    while produced < segment.frame_count && !dec_cancel.load(Ordering::Acquire) {
                        let mut buf = loop {
                            if dec_cancel.load(Ordering::Acquire) {
                                break Vec::new();
                            }
                            match decode_pool_rx.recv_timeout(CHANNEL_POLL_TIMEOUT) {
                                Ok(b) => break b,
                                Err(RecvTimeoutError::Timeout) => continue,
                                Err(RecvTimeoutError::Disconnected) => break Vec::new(),
                            }
                        };
                        if buf.is_empty() || dec_cancel.load(Ordering::Acquire) {
                            break;
                        }

                        if !hit_eof {
                            let mut offset = 0usize;
                            while offset < decode_nv12_bytes {
                                match stdout.read(&mut buf[offset..]) {
                                    Ok(0) => {
                                        if offset == 0 {
                                            buf.copy_from_slice(&last_frame);
                                        } else {
                                            buf[offset..].fill(0);
                                        }
                                        hit_eof = true;
                                        break;
                                    }
                                    Ok(n) => offset += n,
                                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
                                        continue
                                    }
                                    Err(err) => {
                                        if !dec_cancel.load(Ordering::Acquire) {
                                            record_err(
                                                &dec_error,
                                                &dec_cancel,
                                                format!("读取导出解码帧失败: {err}"),
                                            );
                                        }
                                        hit_eof = true;
                                        break;
                                    }
                                }
                            }
                            if !hit_eof {
                                last_frame.copy_from_slice(&buf);
                            }
                        } else {
                            buf.copy_from_slice(&last_frame);
                        }

                        let mut to_send = (frame_idx, buf);
                        loop {
                            if dec_cancel.load(Ordering::Acquire) {
                                break;
                            }
                            match decoded_tx.send_timeout(to_send, CHANNEL_POLL_TIMEOUT) {
                                Ok(()) => break,
                                Err(SendTimeoutError::Timeout(v)) => to_send = v,
                                Err(SendTimeoutError::Disconnected(_)) => {
                                    dec_cancel.store(true, Ordering::Release);
                                    break;
                                }
                            }
                        }
                        frame_idx += 1;
                        produced += 1;
                    }

                    drop(stdout);
                    terminate_child_slot(&dec_child_slot);
                }
                drop(decoded_tx);
            })
            .map_err(|err| {
                terminate_child_slot(&encoder_child);
                remove_temp_file_with_retry(&temp_path);
                AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法启动原生导出解码线程".into(),
                    detail: Some(err.to_string()),
                }
            })?;

        // Thread 2a: GPU submit (upload NV12 + 6-layer composite + NV12 pack -> staging slot)
        let gpu_submit_cancel = cancel_flag.clone();
        let gpu_submit_error = error_slot.clone();
        let gpu_submit_comp = compositor.clone();
        let gpu_clips = request.clips;
        let gpu_width = request.width;
        let gpu_height = request.height;
        let gpu_src_w = source_media.project.source_media.width;
        let gpu_src_h = source_media.project.source_media.height;
        let gpu_fps = request.fps.max(1);

        let gpu_submit_thread = match thread::Builder::new()
            .name(format!("xstudio-export-gpu-submit-{seq}"))
            .spawn(move || {
                let timeline_map = TimelineMap::new(&gpu_clips);
                let mut ptr_engine = pointer_engine;

                while !gpu_submit_cancel.load(Ordering::Acquire) {
                    let (frame_idx, src_buf) = match decoded_rx.recv_timeout(CHANNEL_POLL_TIMEOUT) {
                        Ok(pair) => pair,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    };

                    let slot = loop {
                        if gpu_submit_cancel.load(Ordering::Acquire) {
                            let _ = decode_pool_tx.try_send(src_buf);
                            return;
                        }
                        match slot_pool_rx.recv_timeout(CHANNEL_POLL_TIMEOUT) {
                            Ok(s) => break s,
                            Err(RecvTimeoutError::Timeout) => continue,
                            Err(RecvTimeoutError::Disconnected) => {
                                let _ = decode_pool_tx.try_send(src_buf);
                                return;
                            }
                        }
                    };

                    let scene = evaluate_frame_scene(
                        frame_idx,
                        gpu_fps,
                        gpu_width,
                        gpu_height,
                        gpu_src_w,
                        gpu_src_h,
                        &timeline_map,
                        &zooms,
                        &cursor_cfg,
                        ptr_engine.as_mut(),
                    );
                    if let Err(err) =
                        gpu_submit_comp.submit_frame(slot, &src_buf, &appearance, &scene)
                    {
                        let _ = decode_pool_tx.try_send(src_buf);
                        record_err(&gpu_submit_error, &gpu_submit_cancel, err);
                        break;
                    }
                    let _ = decode_pool_tx.try_send(src_buf);

                    let mut item = (frame_idx, slot);
                    loop {
                        if gpu_submit_cancel.load(Ordering::Acquire) {
                            return;
                        }
                        match readback_tx.send_timeout(item, CHANNEL_POLL_TIMEOUT) {
                            Ok(()) => break,
                            Err(SendTimeoutError::Timeout(v)) => item = v,
                            Err(SendTimeoutError::Disconnected(_)) => return,
                        }
                    }
                }
                drop(readback_tx);
            }) {
            Ok(h) => h,
            Err(err) => {
                cancel_flag.store(true, Ordering::Release);
                terminate_child_slot(&decoder_child);
                terminate_child_slot(&encoder_child);
                let _ = decode_thread.join();
                remove_temp_file_with_retry(&temp_path);
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法启动原生 GPU 提交线程".into(),
                    detail: Some(err.to_string()),
                });
            }
        };

        // Thread 2b: Dedicated GPU readback & memcpy thread (overlaps CPU copy with GPU execution)
        let gpu_rb_cancel = cancel_flag.clone();
        let gpu_rb_error = error_slot.clone();
        let gpu_rb_comp = compositor;
        let gpu_encode_pool_tx = encode_pool_tx.clone();

        let gpu_readback_thread = match thread::Builder::new()
            .name(format!("xstudio-export-gpu-readback-{seq}"))
            .spawn(move || {
                while !gpu_rb_cancel.load(Ordering::Acquire) {
                    let (frame_idx, slot) = match readback_rx.recv_timeout(CHANNEL_POLL_TIMEOUT) {
                        Ok(pair) => pair,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    };

                    let mut out_buf = loop {
                        if gpu_rb_cancel.load(Ordering::Acquire) {
                            let _ = slot_pool_tx.try_send(slot);
                            return;
                        }
                        match encode_pool_rx.recv_timeout(CHANNEL_POLL_TIMEOUT) {
                            Ok(b) => break b,
                            Err(RecvTimeoutError::Timeout) => continue,
                            Err(RecvTimeoutError::Disconnected) => {
                                let _ = slot_pool_tx.try_send(slot);
                                return;
                            }
                        }
                    };

                    if let Err(err) = gpu_rb_comp.readback_frame(slot, &mut out_buf) {
                        let _ = slot_pool_tx.try_send(slot);
                        let _ = gpu_encode_pool_tx.try_send(out_buf);
                        record_err(&gpu_rb_error, &gpu_rb_cancel, err);
                        break;
                    }
                    let _ = slot_pool_tx.try_send(slot);

                    let mut item = (frame_idx, out_buf);
                    loop {
                        if gpu_rb_cancel.load(Ordering::Acquire) {
                            return;
                        }
                        match encoded_tx.send_timeout(item, CHANNEL_POLL_TIMEOUT) {
                            Ok(()) => break,
                            Err(SendTimeoutError::Timeout(v)) => item = v,
                            Err(SendTimeoutError::Disconnected(_)) => return,
                        }
                    }
                }
                drop(encoded_tx);
            }) {
            Ok(h) => h,
            Err(err) => {
                cancel_flag.store(true, Ordering::Release);
                terminate_child_slot(&decoder_child);
                terminate_child_slot(&encoder_child);
                let _ = decode_thread.join();
                let _ = gpu_submit_thread.join();
                remove_temp_file_with_retry(&temp_path);
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法启动原生 GPU 读回线程".into(),
                    detail: Some(err.to_string()),
                });
            }
        };

        // Thread 3: Encoder feeder with early hardware fallback & 10Hz progress
        let writer_cancel = cancel_flag.clone();
        let writer_error_slot = error_slot.clone();
        let writer_export_id = export_id.clone();
        let writer_ffmpeg_bin = ffmpeg_bin.clone();
        let writer_temp_path = stage_output_path.clone();
        let writer_emitter = emitter.clone();
        let writer_encoder_child = encoder_child.clone();
        let writer_audio_plan = audio_plan;
        let writer_width = request.width;
        let writer_height = request.height;
        let writer_fps = request.fps;

        let writer_thread = match thread::Builder::new()
            .name(format!("xstudio-export-writer-{seq}"))
            .spawn(move || -> Result<u64, String> {
                let mut feeder = ExportEarlyFallbackFeeder::new(
                    fallback_chain,
                    initial_encoder_idx,
                    Box::new(initial_sink),
                    move |next_encoder| {
                        let sink = FfmpegExportSink::spawn_nv12(
                            &writer_ffmpeg_bin,
                            writer_width,
                            writer_height,
                            writer_fps,
                            next_encoder,
                            writer_audio_plan.as_ref(),
                            &writer_temp_path,
                            writer_encoder_child.clone(),
                        )?;
                        Ok(Box::new(sink) as Box<dyn ExportEncoderSink>)
                    },
                );
                let mut encoded_frames = 0u64;
                let started = Instant::now();
                let mut last_progress = started;

                let mut emit_progress = |frames: u64, active_encoder: &str, force: bool| {
                    let now = Instant::now();
                    if force
                        || now.saturating_duration_since(last_progress) >= PROGRESS_INTERVAL
                        || frames == total_frames
                    {
                        last_progress = now;
                        let elapsed = now
                            .saturating_duration_since(started)
                            .as_secs_f64()
                            .max(0.001);
                        let raw_percent = (frames as f64 / total_frames as f64 * 100.0)
                            .clamp(0.0, 100.0);
                        writer_emitter(ExportProgressPayload {
                            export_id: writer_export_id.clone(),
                            encoded_frames: frames,
                            total_frames,
                            percent: if is_gif {
                                raw_percent * 0.75
                            } else {
                                raw_percent
                            },
                            speed_fps: frames as f64 / elapsed,
                            active_encoder: if is_gif {
                                format!("gif ({active_encoder})")
                            } else {
                                active_encoder.to_string()
                            },
                        });
                    }
                };

                while encoded_frames < total_frames {
                    if writer_cancel.load(Ordering::Acquire) {
                        feeder.flush_and_close();
                        return Err("导出已取消".into());
                    }
                    match encoded_rx.recv_timeout(CHANNEL_POLL_TIMEOUT) {
                        Ok((_idx, buf)) => match feeder.write_frame(&buf, &writer_cancel) {
                            Ok(switched) => {
                                let _ = encode_pool_tx.try_send(buf);
                                encoded_frames += 1;
                                emit_progress(encoded_frames, feeder.active_encoder(), switched);
                            }
                            Err(msg) => {
                                let _ = encode_pool_tx.try_send(buf);
                                feeder.flush_and_close();
                                if !writer_cancel.load(Ordering::Acquire) {
                                    let mut guard = writer_error_slot.lock();
                                    if guard.is_none() {
                                        *guard = Some(msg.clone());
                                    }
                                    writer_cancel.store(true, Ordering::Release);
                                }
                                return Err(msg);
                            }
                        },
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }

                feeder.flush_and_close();
                if encoded_frames < total_frames && !writer_cancel.load(Ordering::Acquire) {
                    return Err(format!(
                        "导出帧数不完整: 仅收到 {encoded_frames} / {total_frames} 帧"
                    ));
                }
                Ok(encoded_frames)
            }) {
            Ok(h) => h,
            Err(err) => {
                cancel_flag.store(true, Ordering::Release);
                terminate_child_slot(&decoder_child);
                terminate_child_slot(&encoder_child);
                let _ = decode_thread.join();
                let _ = gpu_submit_thread.join();
                let _ = gpu_readback_thread.join();
                remove_temp_file_with_retry(&stage_output_path);
                remove_temp_file_with_retry(&temp_path);
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法启动导出编码写入线程".into(),
                    detail: Some(err.to_string()),
                });
            }
        };

        self.cancel_tokens
            .lock()
            .insert(export_id.clone(), cancel_flag.clone());
        self.sessions.lock().insert(
            export_id.clone(),
            ActiveExportSession {
                export_id: export_id.clone(),
                port: 0,
                is_audio_only: false,
                is_gif,
                is_native_gpu: true,
                total_frames,
                ffmpeg_bin,
                output_path,
                temp_path,
                gif_stage_mp4_path,
                gif_palette_path,
                emitter: Some(emitter),
                cancel_flag,
                finish_flag,
                error_slot,
                active_streams: Arc::new(Mutex::new(HashMap::new())),
                encoder_child,
                decoder_child,
                conn_handles: Arc::new(Mutex::new(Vec::new())),
                native_threads: vec![decode_thread, gpu_submit_thread, gpu_readback_thread],
                accept_thread: None,
                writer_thread: Some(writer_thread),
                stderr_thread: None,
            },
        );

        Ok(StartExportResponse {
            export_id,
            frame_stream_port: 0,
            auth_token: String::new(),
            selected_encoder: if is_gif {
                format!("gif ({selected_encoder})")
            } else {
                selected_encoder
            },
            decode_width: source_media.decode_width,
            decode_height: source_media.decode_height,
        })
    }

    pub fn finish_session(&self, export_id: &str) -> Result<SavedFileResponse, AppError> {
        let mut session = self.sessions.lock().remove(export_id).ok_or_else(|| AppError {
            code: AppErrorCode::InvalidStateTransition,
            message: format!("未找到活跃的导出会话: {export_id}"),
            detail: None,
        })?;
        let _cleanup_token = scopeguard_remove_token(&self.cancel_tokens, export_id);

        if session.is_audio_only {
            let child = session.encoder_child.lock().take().ok_or_else(|| AppError {
                code: AppErrorCode::InvalidStateTransition,
                message: "音频导出子进程已结束".into(),
                detail: None,
            })?;
            wait_child_cancellable(
                child,
                &session.cancel_flag,
                &session.temp_path,
                session.stderr_thread.take(),
                "M4A 音频导出",
            )?;
            if session.cancel_flag.load(Ordering::Acquire) {
                let _ = std::fs::remove_file(&session.temp_path);
                return Err(AppError {
                    code: AppErrorCode::ExportCancelled,
                    message: "导出已取消".into(),
                    detail: None,
                });
            }
            atomic_replace_export_file(&session.temp_path, &session.output_path)?;
            let file_size_bytes = std::fs::metadata(&session.output_path)
                .map(|m| m.len())
                .unwrap_or(0);
            return Ok(SavedFileResponse {
                output_path: session.output_path.to_string_lossy().into_owned(),
                file_size_bytes,
            });
        }

        if session.is_native_gpu {
            for h in std::mem::take(&mut session.native_threads) {
                let _ = h.join();
            }
        } else {
            session.finish_flag.store(true, Ordering::Release);
            session.wake_listener();

            if let Some(h) = session.accept_thread.take() {
                let _ = h.join();
            }
            session.terminate_decoder();
            session.shutdown_all_streams();
            session.join_all_connections();
        }

        let worker_res = session
            .writer_thread
            .take()
            .map(|h| {
                h.join()
                    .map_err(|_| "导出编码写入线程异常中止".to_string())
                    .and_then(|r| r)
            })
            .unwrap_or(Ok(0));

        let recorded_error = session.error_slot.lock().take();
        let has_recorded_error = recorded_error.is_some();
        let failure = recorded_error.or_else(|| worker_res.err());

        if let Some(err) = failure {
            session.terminate_encoder();
            session.shutdown_all_streams();
            let _ = std::fs::remove_file(&session.temp_path);
            if let Some(p) = &session.gif_stage_mp4_path {
                remove_temp_file_with_retry(p);
            }
            if let Some(p) = &session.gif_palette_path {
                remove_temp_file_with_retry(p);
            }
            let code = if !has_recorded_error && session.cancel_flag.load(Ordering::Acquire) {
                AppErrorCode::ExportCancelled
            } else {
                AppErrorCode::EncoderInitFailed
            };
            return Err(AppError {
                code,
                message: "导出编码未完成".into(),
                detail: Some(err),
            });
        }

        let stage_path_ref = session
            .gif_stage_mp4_path
            .as_deref()
            .unwrap_or(&session.temp_path);
        if let Some(child) = session.encoder_child.lock().take() {
            if let Err(err) = wait_child_cancellable(
                child,
                &session.cancel_flag,
                stage_path_ref,
                session.stderr_thread.take(),
                "导出",
            ) {
                if let Some(p) = &session.gif_stage_mp4_path {
                    remove_temp_file_with_retry(p);
                }
                if let Some(p) = &session.gif_palette_path {
                    remove_temp_file_with_retry(p);
                }
                remove_temp_file_with_retry(&session.temp_path);
                return Err(err);
            }
        }

        if session.cancel_flag.load(Ordering::Acquire) {
            remove_temp_file_with_retry(&session.temp_path);
            if let Some(p) = &session.gif_stage_mp4_path {
                remove_temp_file_with_retry(p);
            }
            if let Some(p) = &session.gif_palette_path {
                remove_temp_file_with_retry(p);
            }
            return Err(AppError {
                code: AppErrorCode::ExportCancelled,
                message: "导出已取消".into(),
                detail: None,
            });
        }

        if session.is_gif {
            let gif_res = (|| -> Result<(), AppError> {
                let stage_mp4 = session.gif_stage_mp4_path.as_ref().ok_or_else(|| AppError {
                    code: AppErrorCode::InvalidStateTransition,
                    message: "缺少 GIF 中间视频路径".into(),
                    detail: None,
                })?;
                let palette_path = session.gif_palette_path.as_ref().ok_or_else(|| AppError {
                    code: AppErrorCode::InvalidStateTransition,
                    message: "缺少 GIF 调色板路径".into(),
                    detail: None,
                })?;

                let emit_gif_stage = |percent: f64, label: &str| {
                    if let Some(emitter) = &session.emitter {
                        emitter(ExportProgressPayload {
                            export_id: session.export_id.clone(),
                            encoded_frames: session.total_frames,
                            total_frames: session.total_frames,
                            percent,
                            speed_fps: 0.0,
                            active_encoder: label.to_string(),
                        });
                    }
                };

                // Pass 1: 生成全局 256 色最优调色板
                emit_gif_stage(80.0, "gif (palettegen)");
                let palette_args = build_gif_palettegen_ffmpeg_args(stage_mp4, palette_path);
                let palette_refs: Vec<&str> = palette_args.iter().map(String::as_str).collect();
                let mut palette_child = spawn_media_command(
                    &session.ffmpeg_bin,
                    &palette_refs,
                    Stdio::null(),
                    Stdio::null(),
                    Stdio::piped(),
                )
                .map_err(|err| AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "启动 GIF 调色板生成 FFmpeg 子进程失败".into(),
                    detail: Some(err),
                })?;
                let palette_stderr = palette_child.stderr.take().map(spawn_stderr_drain);
                *session.encoder_child.lock() = Some(palette_child);
                if let Some(child) = session.encoder_child.lock().take() {
                    wait_child_cancellable(
                        child,
                        &session.cancel_flag,
                        palette_path,
                        palette_stderr,
                        "GIF 调色板生成",
                    )?;
                }

                // Pass 2: 应用调色板生成最终 GIF
                emit_gif_stage(90.0, "gif (paletteuse)");
                let gif_args =
                    build_gif_paletteuse_ffmpeg_args(stage_mp4, palette_path, &session.temp_path);
                let gif_refs: Vec<&str> = gif_args.iter().map(String::as_str).collect();
                let mut gif_child = spawn_media_command(
                    &session.ffmpeg_bin,
                    &gif_refs,
                    Stdio::null(),
                    Stdio::null(),
                    Stdio::piped(),
                )
                .map_err(|err| AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "启动 GIF 编码 FFmpeg 子进程失败".into(),
                    detail: Some(err),
                })?;
                let gif_stderr = gif_child.stderr.take().map(spawn_stderr_drain);
                *session.encoder_child.lock() = Some(gif_child);
                if let Some(child) = session.encoder_child.lock().take() {
                    wait_child_cancellable(
                        child,
                        &session.cancel_flag,
                        &session.temp_path,
                        gif_stderr,
                        "GIF 编码",
                    )?;
                }
                emit_gif_stage(99.0, "gif (paletteuse)");
                Ok(())
            })();

            if let Some(p) = &session.gif_stage_mp4_path {
                remove_temp_file_with_retry(p);
            }
            if let Some(p) = &session.gif_palette_path {
                remove_temp_file_with_retry(p);
            }
            if let Err(err) = gif_res {
                remove_temp_file_with_retry(&session.temp_path);
                return Err(err);
            }
        }

        atomic_replace_export_file(&session.temp_path, &session.output_path)?;

        let file_size_bytes = std::fs::metadata(&session.output_path)
            .map(|m| m.len())
            .unwrap_or(0);

        Ok(SavedFileResponse {
            output_path: session.output_path.to_string_lossy().into_owned(),
            file_size_bytes,
        })
    }

    pub fn cancel_session(&self, export_id: &str) -> Result<(), AppError> {
        let maybe_session = self.sessions.lock().remove(export_id);
        let maybe_token = self.cancel_tokens.lock().remove(export_id);
        let Some(mut session) = maybe_session else {
            if let Some(token) = maybe_token {
                token.store(true, Ordering::Release);
                return Ok(());
            }
            return Err(AppError {
                code: AppErrorCode::InvalidStateTransition,
                message: format!("未找到活跃的导出会话: {export_id}"),
                detail: None,
            });
        };

        // 先置取消标志并立即并行向解码/编码子进程发送终止信号，同时关闭监听与全部活跃连接，
        // 避免串行等待高内存 FFmpeg 进程退出拉长取消耗时。
        session.cancel_flag.store(true, Ordering::Release);
        let decoder_child = kill_child_nowait(&session.decoder_child);
        let encoder_child = kill_child_nowait(&session.encoder_child);
        session.wake_listener();
        session.shutdown_all_streams();

        if let Some(h) = session.accept_thread.take() {
            let _ = h.join();
        }
        session.join_all_connections();
        for h in std::mem::take(&mut session.native_threads) {
            let _ = h.join();
        }
        if let Some(h) = session.writer_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = session.stderr_thread.take() {
            let _ = h.join();
        }
        if let Some(mut child) = decoder_child {
            let _ = child.wait();
        }
        if let Some(mut child) = encoder_child {
            let _ = child.wait();
        }
        remove_temp_file_with_retry(&session.temp_path);
        if let Some(p) = &session.gif_stage_mp4_path {
            remove_temp_file_with_retry(p);
        }
        if let Some(p) = &session.gif_palette_path {
            remove_temp_file_with_retry(p);
        }
        Ok(())
    }
}

struct CancelTokenGuard<'a> {
    tokens: &'a Mutex<HashMap<String, Arc<AtomicBool>>>,
    export_id: String,
}

impl Drop for CancelTokenGuard<'_> {
    fn drop(&mut self) {
        self.tokens.lock().remove(&self.export_id);
    }
}

fn scopeguard_remove_token<'a>(
    tokens: &'a Mutex<HashMap<String, Arc<AtomicBool>>>,
    export_id: &str,
) -> CancelTokenGuard<'a> {
    CancelTokenGuard {
        tokens,
        export_id: export_id.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::schema::AudioMixConfig;

    fn sample_request(width: u32, height: u32, format: ExportFormat) -> StartExportRequest {
        StartExportRequest {
            project_file_path: "C:\\tmp\\a.xstudio\\project.xsc".into(),
            output_path: "C:\\tmp\\out.mp4".into(),
            width,
            height,
            fps: 30,
            format,
            total_frames: 30,
            clips: Vec::new(),
            audio_mix: AudioMixConfig {
                system_volume: 100.0,
                mic_volume: 100.0,
                ducking_enabled: false,
            },
            appearance: None,
            cursor: None,
            zooms: None,
            use_native_gpu: None,
        }
    }

    #[test]
    fn validate_export_allows_12_resolutions_and_3_formats() {
        for &(w, h) in &ALLOWED_EXPORT_RESOLUTIONS {
            assert_eq!(w % 2, 0);
            assert_eq!(h % 2, 0);
            assert!(validate_export_request(&sample_request(w, h, ExportFormat::Mp4H264)).is_ok());
            assert!(validate_export_request(&sample_request(w, h, ExportFormat::Mp4Hevc)).is_ok());
        }
        assert!(validate_export_request(&sample_request(0, 0, ExportFormat::M4aAudio)).is_ok());
        assert_eq!(
            validate_export_request(&sample_request(1921, 1080, ExportFormat::Mp4H264))
                .unwrap_err()
                .code,
            AppErrorCode::InvalidRegionBounds
        );
        assert_eq!(
            validate_export_request(&sample_request(1280, 720, ExportFormat::Mp4H264))
                .unwrap_err()
                .code,
            AppErrorCode::InvalidRegionBounds
        );
        let mut bad_fps = sample_request(1920, 1080, ExportFormat::Mp4H264);
        bad_fps.fps = 24;
        assert_eq!(
            validate_export_request(&bad_fps).unwrap_err().code,
            AppErrorCode::InvalidStateTransition
        );

        let mut gif_ok = sample_request(1280, 720, ExportFormat::Gif);
        gif_ok.fps = 15;
        assert!(validate_export_request(&gif_ok).is_ok());

        let mut gif_odd = sample_request(855, 480, ExportFormat::Gif);
        gif_odd.fps = 15;
        assert_eq!(
            validate_export_request(&gif_odd).unwrap_err().code,
            AppErrorCode::InvalidRegionBounds
        );

        let mut gif_bad_fps = sample_request(1280, 720, ExportFormat::Gif);
        gif_bad_fps.fps = 60;
        assert_eq!(
            validate_export_request(&gif_bad_fps).unwrap_err().code,
            AppErrorCode::InvalidStateTransition
        );

        let part_gif = build_temp_export_path(Path::new(r"C:\tmp\demo.gif"), ExportFormat::Gif);
        assert!(part_gif.to_string_lossy().ends_with(".part.gif"));

        let pal_args = build_gif_palettegen_ffmpeg_args(
            Path::new(r"C:\tmp\demo.gif.gif-stage.mp4"),
            Path::new(r"C:\tmp\demo.gif.gif-palette.png"),
        );
        assert!(pal_args.contains(&"palettegen=stats_mode=diff".to_string()));
        let gif_args = build_gif_paletteuse_ffmpeg_args(
            Path::new(r"C:\tmp\demo.gif.gif-stage.mp4"),
            Path::new(r"C:\tmp\demo.gif.gif-palette.png"),
            Path::new(r"C:\tmp\demo.gif.part.gif"),
        );
        assert!(gif_args.contains(&"paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle".to_string()));
        assert!(gif_args.contains(&"-loop".to_string()));
    }

    #[test]
    fn select_video_encoder_rejects_empty_hevc() {
        let report = crate::commands::export_cmd::HardwareEncoderReport {
            h264: vec!["libx264".into()],
            hevc: vec![],
            preferred_h264: "libx264".into(),
            preferred_hevc: String::new(),
        };
        assert_eq!(
            select_video_encoder_from_report(&report, ExportFormat::Mp4H264).unwrap(),
            "libx264"
        );
        assert_eq!(
            select_video_encoder_from_report(&report, ExportFormat::Mp4Hevc)
                .unwrap_err()
                .code,
            AppErrorCode::EncoderInitFailed
        );
    }

    #[test]
    fn audio_filter_plan_covers_4_combinations_and_pre_volume_ducking() {
        let clips = vec![
            TimelineClip {
                id: "c1".into(),
                label: "A".into(),
                source_start: 0.5,
                source_end: 2.0,
            },
            TimelineClip {
                id: "c2".into(),
                label: "B".into(),
                source_start: 4.0,
                source_end: 6.0,
            },
        ];
        let mix_duck = AudioMixConfig {
            system_volume: 90.0,
            mic_volume: 150.0,
            ducking_enabled: true,
        };
        let sys = Path::new("audio_sys.wav");
        let mic = Path::new("audio_mic.wav");

        // 组合 A：双轨 + Ducking 开启
        let plan_a_duck = build_audio_filter_plan(1, Some(sys), Some(mic), &clips, &mix_duck)
            .expect("combo A plan");
        assert_eq!(plan_a_duck.inputs.len(), 2);
        let fg = &plan_a_duck.filter_complex;
        assert!(fg.contains("[1:a]atrim=start=0.500000:end=2.000000,asetpts=PTS-STARTPTS[sys_0]"));
        assert!(fg.contains("[2:a]atrim=start=4.000000:end=6.000000,asetpts=PTS-STARTPTS[mic_1]"));
        assert!(fg.contains("[sys_0][sys_1]concat=n=2:v=0:a=1[sys_cat]"));
        assert!(fg.contains("[mic_0][mic_1]concat=n=2:v=0:a=1[mic_cat]"));
        let split_pos = fg.find("[mic_cat]asplit=2[mic_sc][mic_pre]").unwrap();
        let vol_pos = fg.find("[mic_pre]volume=1.5000[mic_main]").unwrap();
        assert!(split_pos < vol_pos, "mic_sc 必须在 volume 之前分流");
        assert!(fg.contains("sidechaincompress=threshold=0.0178:ratio=4:attack=60:release=350:level_sc=1:mix=0.88[sys_ducked]"));
        assert!(fg.contains("amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.891:attack=5:release=50[aout]"));

        // 组合 A：双轨 + Ducking 关闭
        let mix_no_duck = AudioMixConfig {
            ducking_enabled: false,
            ..mix_duck.clone()
        };
        let plan_a_plain = build_audio_filter_plan(1, Some(sys), Some(mic), &clips, &mix_no_duck)
            .expect("combo A plain");
        assert!(!plan_a_plain.filter_complex.contains("sidechaincompress"));
        assert!(plan_a_plain
            .filter_complex
            .contains("[sys_vol][mic_main]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.891[aout]"));

        // 组合 B：仅系统音
        let plan_b =
            build_audio_filter_plan(0, Some(sys), None, &clips, &mix_duck).expect("combo B");
        assert_eq!(plan_b.inputs, vec![sys.to_path_buf()]);
        assert!(plan_b
            .filter_complex
            .ends_with("[sys_cat]volume=0.9000,alimiter=limit=0.891[aout]"));

        // 组合 C：仅麦克风
        let plan_c =
            build_audio_filter_plan(0, None, Some(mic), &clips, &mix_duck).expect("combo C");
        assert_eq!(plan_c.inputs, vec![mic.to_path_buf()]);
        assert!(plan_c
            .filter_complex
            .ends_with("[mic_cat]volume=1.5000,alimiter=limit=0.891[aout]"));

        // 组合 D：双轨均无
        assert!(build_audio_filter_plan(0, None, None, &clips, &mix_duck).is_none());
    }

    #[test]
    fn export_and_raw_ffmpeg_args_match_contract() {
        let hevc_args = build_export_ffmpeg_args(
            3840,
            2160,
            60,
            "hevc_nvenc",
            None,
            Path::new(r"C:\tmp\out.mp4.part.mp4"),
        );
        assert!(hevc_args.windows(2).any(|w| w == ["-tag:v", "hvc1"]));
        assert!(hevc_args.windows(2).any(|w| w == ["-pix_fmt", "yuv420p"]));
        assert!(hevc_args.windows(2).any(|w| w == ["-movflags", "+faststart"]));
        assert!(!hevc_args.iter().any(|a| a == "-c:a" || a == "-filter_complex"));

        let plan = AudioFilterPlan {
            inputs: vec![PathBuf::from("audio_sys.wav")],
            filter_complex: "[0:a]asetpts=PTS-STARTPTS[sys_cat];[sys_cat]volume=1.0000,alimiter=limit=0.891[aout]".into(),
            output_label: "[aout]",
        };
        let m4a_args = build_m4a_export_ffmpeg_args(&plan, Path::new(r"C:\tmp\a.m4a.part.m4a"));
        assert!(m4a_args.iter().any(|a| a == "-vn"));
        assert!(m4a_args.windows(2).any(|w| w == ["-c:a", "aac"]));
        assert!(m4a_args.windows(2).any(|w| w == ["-b:a", "256k"]));
        assert!(m4a_args.windows(2).any(|w| w == ["-ar", "48000"]));
        assert!(m4a_args.windows(2).any(|w| w == ["-movflags", "+faststart"]));

        let raw_args = build_save_raw_ffmpeg_args(
            Path::new("raw_screen.mp4"),
            Some(Path::new("audio_sys.wav")),
            None,
            Path::new(r"C:\tmp\raw.mp4.part.mp4"),
        );
        assert!(raw_args.windows(2).any(|w| w == ["-c:v", "copy"]));
        assert!(raw_args.windows(2).any(|w| w == ["-c:a", "aac"]));
        assert!(raw_args.windows(2).any(|w| w == ["-b:a", "192k"]));
        assert!(raw_args.windows(2).any(|w| w == ["-movflags", "+faststart"]));
    }

    #[test]
    fn check_output_file_writable_detects_exclusive_lock() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let file_path = std::env::temp_dir().join(format!(
            "xstudio-lock-test-{nanos}-{}.mp4",
            std::process::id()
        ));
        let holder = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(1) // FILE_SHARE_READ (simulates media player holding file)
            .open(&file_path)
            .unwrap();
        let err = check_output_file_writable(&file_path).expect_err("locked file must fail");
        assert_eq!(err.code, AppErrorCode::OutputFileLocked);
        drop(holder);
        assert!(check_output_file_writable(&file_path).is_ok());
        let _ = std::fs::remove_file(&file_path);
    }

    #[test]
    fn m4a_export_rejects_combo_d_silent_project() {
        use crate::project::storage::{
            build_initial_project, save_project_atomic, InitialProjectParams, PROJECT_FILE_NAME,
        };
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("xstudio-m4a-silent-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let project_file = dir.join(PROJECT_FILE_NAME);
        let project = build_initial_project(InitialProjectParams {
            project_id: "silent-1".into(),
            title: "silent".into(),
            width: 1920,
            height: 1080,
            fps: 30,
            duration_sec: 1.0,
            has_system_audio: false,
            has_mic_audio: false,
        });
        save_project_atomic(&project_file, &project).unwrap();
        if resolve_media_binary("ffmpeg").is_ok() {
            let manager = ExportManager::default();
            let cache = EncoderProbeCache::default();
            let req = StartExportRequest {
                project_file_path: project_file.to_string_lossy().into_owned(),
                output_path: dir.join("out.m4a").to_string_lossy().into_owned(),
                width: 0,
                height: 0,
                fps: 30,
                format: ExportFormat::M4aAudio,
                total_frames: 0,
                clips: project.clips,
                audio_mix: project.audio_mix,
                appearance: None,
                cursor: None,
                zooms: None,
                use_native_gpu: None,
            };
            let err = manager
                .start_session_with_emitter(&cache, req, Arc::new(|_| {}))
                .expect_err("silent project must reject M4A");
            assert_eq!(err.code, AppErrorCode::InvalidStateTransition);
            assert!(err.message.contains("M4A"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn temp_export_path_and_auth_token_format() {
        let part_mp4 = build_temp_export_path(Path::new(r"C:\tmp\demo.mp4"), ExportFormat::Mp4H264);
        assert!(part_mp4.to_string_lossy().ends_with("demo.mp4.part.mp4"));
        let part_m4a = build_temp_export_path(Path::new(r"C:\tmp\demo.m4a"), ExportFormat::M4aAudio);
        assert!(part_m4a.to_string_lossy().ends_with("demo.m4a.part.m4a"));
        let token = generate_auth_token(1);
        assert_eq!(token.len(), AUTH_TOKEN_LEN);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn compute_decode_dimensions_downscales_4k_and_keeps_smaller_even() {
        assert_eq!(compute_decode_dimensions(3840, 2160, 1920, 1080), (1920, 1080));
        assert_eq!(compute_decode_dimensions(1920, 1080, 1920, 1080), (1920, 1080));
        assert_eq!(compute_decode_dimensions(1280, 720, 1920, 1080), (1280, 720));
        assert_eq!(compute_decode_dimensions(2560, 1440, 1920, 1080), (1920, 1080));
        assert_eq!(compute_decode_dimensions(1281, 721, 1920, 1080), (1280, 720));
    }

    #[test]
    fn plan_clip_decode_segments_matches_total_frames_and_handles_empty() {
        let empty = plan_clip_decode_segments(&[], 60, 10);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].frame_count, 10);

        let clips = vec![
            TimelineClip {
                id: "c1".into(),
                label: "A".into(),
                source_start: 1.0,
                source_end: 2.0,
            },
            TimelineClip {
                id: "c2".into(),
                label: "B".into(),
                source_start: 5.0,
                source_end: 6.5,
            },
        ];
        let segs = plan_clip_decode_segments(&clips, 30, 75);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].frame_count, 30);
        assert_eq!(segs[1].frame_count, 45);
        assert!((segs[0].source_start - 1.0).abs() < 1e-6);
        assert!((segs[1].source_start - 5.0).abs() < 1e-6);
        assert_eq!(segs.iter().map(|s| s.frame_count).sum::<u64>(), 75);
    }

    #[test]
    fn build_decode_ffmpeg_args_omits_hwaccel_and_duration_flag() {
        let seg = DecodeSegment {
            source_start: 2.5,
            frame_count: 60,
        };
        let args = build_decode_ffmpeg_args(Path::new("raw_screen.mp4"), &seg, 60, 1920, 1080);
        assert!(!args.iter().any(|a| a == "-hwaccel"));
        assert!(!args.iter().any(|a| a == "-t"));
        assert!(args.windows(2).any(|w| w == ["-frames:v", "60"]));
        assert!(args.windows(2).any(|w| w == ["-pix_fmt", "rgba"]));
        assert_eq!(args.last().map(String::as_str), Some("pipe:1"));
    }

    #[test]
    fn reorder_window_rejects_past_and_far_future_frames() {
        let window = DEFAULT_FRAME_POOL_SIZE as u64;
        assert!(is_frame_index_in_window(0, 0, 10, window));
        assert!(is_frame_index_in_window(window - 1, 0, 10, window));
        assert!(!is_frame_index_in_window(window, 0, 10, window));
        assert!(!is_frame_index_in_window(1, 2, 10, window));
        assert!(!is_frame_index_in_window(10, 8, 10, window));
    }

    #[test]
    fn export_buffer_budget_shrinks_for_4k_frames() {
        let bytes_1080p = 1920 * 1080 * 4;
        assert_eq!(compute_export_buffer_budget(bytes_1080p), (2, 4, 4));
        let bytes_2k = 2560 * 1440 * 4;
        assert_eq!(compute_export_buffer_budget(bytes_2k), (2, 4, 4));
        let bytes_4k = 3840 * 2160 * 4;
        assert_eq!(compute_export_buffer_budget(bytes_4k), (1, 2, 2));
        // 4K 下 Rust 侧输出池（2 帧）+ 源帧单缓冲（1 帧）合计 <= 100 MiB。
        let (_, pool_4k, _) = compute_export_buffer_budget(bytes_4k);
        assert!((pool_4k + 1) * bytes_4k < 100 * 1024 * 1024);
    }

    #[test]
    fn auth_token_is_unique_csprng_and_constant_time_checked() {
        let t1 = generate_auth_token(42);
        let t2 = generate_auth_token(42);
        assert_eq!(t1.len(), AUTH_TOKEN_LEN);
        assert_eq!(t2.len(), AUTH_TOKEN_LEN);
        assert_ne!(t1, t2, "相同 seq 也必须生成不可预测的不同随机令牌");
        assert!(constant_time_eq(t1.as_bytes(), t1.as_bytes()));
        assert!(!constant_time_eq(t1.as_bytes(), t2.as_bytes()));
        assert!(!constant_time_eq(b"short", t1.as_bytes()));
    }

    #[test]
    fn read_exact_cancellable_stops_when_cancelled_on_timeout() {
        struct AlwaysTimeout;
        impl Read for AlwaysTimeout {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "timeout",
                ))
            }
        }

        let flag = Arc::new(AtomicBool::new(false));
        let flag_clone = flag.clone();
        let handle = thread::spawn(move || {
            let mut reader = AlwaysTimeout;
            let mut buf = [0u8; 16];
            read_exact_cancellable(&mut reader, &mut buf, &flag_clone)
        });
        thread::sleep(Duration::from_millis(10));
        flag.store(true, Ordering::Release);
        let err = handle.join().unwrap().unwrap_err();
        assert!(err.contains("取消"));
    }

    #[test]
    fn read_http_head_cancellable_treats_idle_reset_as_eof() {
        struct AlwaysReset;
        impl Read for AlwaysReset {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    "wsaeconnreset 10054",
                ))
            }
        }
        let cancel = AtomicBool::new(false);
        let finish = AtomicBool::new(false);
        let mut pending = Vec::new();
        let res = read_http_head_cancellable(&mut AlwaysReset, &mut pending, &cancel, &finish);
        assert!(matches!(res, Ok(None)));

        // Non-empty pending header still fails on abrupt reset.
        let mut partial = b"POST /frame".to_vec();
        let err = read_http_head_cancellable(&mut AlwaysReset, &mut partial, &cancel, &finish);
        assert!(err.is_err());
    }

    #[test]
    fn parse_http_head_extracts_method_token_index_and_length() {
        let raw = b"POST /frame HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Auth-Token: 0123456789abcdef0123456789abcdef\r\nX-Frame-Index: 7\r\nContent-Length: 16\r\nConnection: keep-alive";
        let head = parse_http_head(raw).expect("valid HTTP head");
        assert_eq!(head.method, "POST");
        assert_eq!(head.path, "/frame");
        assert_eq!(head.content_length, 16);
        assert_eq!(head.frame_index, Some(7));
        assert_eq!(
            head.auth_token.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert!(head.keep_alive);
    }

    #[test]
    fn http_responses_include_cors_headers() {
        let mut out = Vec::new();
        write_http_response(&mut out, "403 Forbidden", false);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Access-Control-Allow-Origin: *"));
        assert!(text.contains("Access-Control-Allow-Methods: GET, POST, OPTIONS"));
        assert!(text.contains("X-Frame-Index"));
    }

    #[test]
    fn session_http_auth_conflict_reorder_and_cancel_cleanup() {
        use crate::project::storage::{
            build_initial_project, save_project_atomic, InitialProjectParams, PROJECT_FILE_NAME,
            RAW_VIDEO_NAME,
        };

        let Ok(ffmpeg_bin) = resolve_media_binary("ffmpeg") else {
            return;
        };

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "xstudio-export-it-{nanos}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let video_path = dir.join(RAW_VIDEO_NAME);
        let mut gen = spawn_media_command(
            &ffmpeg_bin,
            &[
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=64x64:r=30:d=0.1",
                "-frames:v",
                "2",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-y",
                video_path.to_str().unwrap(),
            ],
            Stdio::null(),
            Stdio::null(),
            Stdio::null(),
        )
        .unwrap();
        assert!(gen.wait().unwrap().success());

        let project_file = dir.join(PROJECT_FILE_NAME);
        let project = build_initial_project(InitialProjectParams {
            project_id: "it-1".into(),
            title: "it".into(),
            width: 64,
            height: 64,
            fps: 30,
            duration_sec: 2.0 / 30.0,
            has_system_audio: false,
            has_mic_audio: false,
        });
        save_project_atomic(&project_file, &project).unwrap();

        let manager = ExportManager::default();
        let cache = EncoderProbeCache::default();
        let out_mp4 = dir.join("out.mp4");
        let req = StartExportRequest {
            project_file_path: project_file.to_string_lossy().into_owned(),
            output_path: out_mp4.to_string_lossy().into_owned(),
            width: 1920,
            height: 1080,
            fps: 30,
            format: ExportFormat::Mp4H264,
            total_frames: 2,
            clips: project.clips.clone(),
            audio_mix: AudioMixConfig {
                system_volume: 100.0,
                mic_volume: 100.0,
                ducking_enabled: false,
            },
            appearance: None,
            cursor: None,
            zooms: None,
            use_native_gpu: None,
        };

        let resp = manager
            .start_session_with_emitter(&cache, req, Arc::new(|_| {}))
            .expect("start_session should succeed");
        assert_eq!(resp.decode_width, 64);
        assert_eq!(resp.decode_height, 64);

        let decode_frame_bytes = 64 * 64 * 4;
        let out_frame_bytes = 1920 * 1080 * 4;
        // 1. Pull source stream (2 frames)
        let mut src_conn = TcpStream::connect(("127.0.0.1", resp.frame_stream_port)).unwrap();
        let get_req = format!(
            "GET /source-stream HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Auth-Token: {}\r\nConnection: close\r\n\r\n",
            resp.auth_token
        );
        src_conn.write_all(get_req.as_bytes()).unwrap();
        let mut raw_resp = Vec::new();
        src_conn.read_to_end(&mut raw_resp).unwrap();
        let head_end = raw_resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head_str = std::str::from_utf8(&raw_resp[..head_end]).unwrap();
        assert!(head_str.starts_with("HTTP/1.1 200 OK"));
        assert_eq!(raw_resp.len() - (head_end + 4), decode_frame_bytes * 2);

        // 2. Second /source-stream must return 409 Conflict
        let mut src_conn2 = TcpStream::connect(("127.0.0.1", resp.frame_stream_port)).unwrap();
        src_conn2.write_all(get_req.as_bytes()).unwrap();
        let mut raw_resp2 = Vec::new();
        src_conn2.read_to_end(&mut raw_resp2).unwrap();
        assert!(std::str::from_utf8(&raw_resp2)
            .unwrap()
            .starts_with("HTTP/1.1 409 Conflict"));

        // 2b. Unauthenticated probes (0-byte, 1-byte, truncated raw token, invalid Content-Length) must NOT poison the session.
        drop(TcpStream::connect(("127.0.0.1", resp.frame_stream_port)).unwrap());
        {
            let mut short_conn = TcpStream::connect(("127.0.0.1", resp.frame_stream_port)).unwrap();
            let _ = short_conn.write_all(b"G");
        }
        {
            let mut raw_short = TcpStream::connect(("127.0.0.1", resp.frame_stream_port)).unwrap();
            let _ = raw_short.write_all(b"HEAD / HTTP/1.1\r\n");
        }
        {
            let mut bad_cl = TcpStream::connect(("127.0.0.1", resp.frame_stream_port)).unwrap();
            let _ = bad_cl.write_all(b"GET /source-stream HTTP/1.1\r\nContent-Length: nope\r\n\r\n");
            let mut r = Vec::new();
            let _ = bad_cl.read_to_end(&mut r);
            assert!(String::from_utf8_lossy(&r).starts_with("HTTP/1.1 400 Bad Request"));
        }

        // 3. POST frame 1 before frame 0 (out-of-order within reorder window)
        let frame_payload = vec![0x80u8; out_frame_bytes];
        for idx in [1u64, 0u64] {
            let mut c = TcpStream::connect(("127.0.0.1", resp.frame_stream_port)).unwrap();
            let post_head = format!(
                "POST /frame HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Auth-Token: {}\r\nX-Frame-Index: {idx}\r\nContent-Length: {out_frame_bytes}\r\nConnection: close\r\n\r\n",
                resp.auth_token
            );
            c.write_all(post_head.as_bytes()).unwrap();
            c.write_all(&frame_payload).unwrap();
            let mut r = Vec::new();
            c.read_to_end(&mut r).unwrap();
            assert!(std::str::from_utf8(&r).unwrap().starts_with("HTTP/1.1 200 OK"));
        }

        // 3b. Open an idle keep-alive connection (0 bytes sent) to confirm finish_session does not hang
        let _idle_conn = TcpStream::connect(("127.0.0.1", resp.frame_stream_port)).unwrap();
        thread::sleep(Duration::from_millis(20));

        let saved = manager.finish_session(&resp.export_id).unwrap();
        assert!(Path::new(&saved.output_path).is_file());
        assert!(saved.file_size_bytes > 0);
        assert!(!build_temp_export_path(&out_mp4, ExportFormat::Mp4H264).exists());

        // 4. Test 403/431/400 rejection (without poisoning session) & cancel cleanup < 1000ms
        let out_cancel = dir.join("cancel.mp4");
        let req2 = StartExportRequest {
            project_file_path: project_file.to_string_lossy().into_owned(),
            output_path: out_cancel.to_string_lossy().into_owned(),
            width: 1920,
            height: 1080,
            fps: 30,
            format: ExportFormat::Mp4H264,
            total_frames: 2,
            clips: project.clips,
            audio_mix: AudioMixConfig {
                system_volume: 100.0,
                mic_volume: 100.0,
                ducking_enabled: false,
            },
            appearance: None,
            cursor: None,
            zooms: None,
            use_native_gpu: None,
        };
        let resp2 = manager
            .start_session_with_emitter(&cache, req2, Arc::new(|_| {}))
            .unwrap();
        let mut bad_conn = TcpStream::connect(("127.0.0.1", resp2.frame_stream_port)).unwrap();
        bad_conn
            .write_all(
                b"GET /source-stream HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Auth-Token: badtoken\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        let mut bad_resp = Vec::new();
        bad_conn.read_to_end(&mut bad_resp).unwrap();
        assert!(std::str::from_utf8(&bad_resp)
            .unwrap()
            .starts_with("HTTP/1.1 403 Forbidden"));

        // Oversized HTTP header must return 431 and close.
        let mut big_conn = TcpStream::connect(("127.0.0.1", resp2.frame_stream_port)).unwrap();
        let big_prefix = "GET /source-stream HTTP/1.1\r\nX-Pad: ";
        let pad_len = MAX_HTTP_HEADER_BYTES.saturating_sub(big_prefix.len());
        let big_header = format!("{big_prefix}{}", "a".repeat(pad_len));
        big_conn.write_all(big_header.as_bytes()).unwrap();
        let mut big_resp = Vec::new();
        let _ = big_conn.read_to_end(&mut big_resp);
        let big_text = String::from_utf8_lossy(&big_resp);
        assert!(
            big_text.starts_with("HTTP/1.1 431 Request Header Fields Too Large"),
            "unexpected 431 response: {big_text:?}"
        );

        // Out-of-window X-Frame-Index must return 400 and close.
        let mut oob_conn = TcpStream::connect(("127.0.0.1", resp2.frame_stream_port)).unwrap();
        let oob_req = format!(
            "POST /frame HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Auth-Token: {}\r\nX-Frame-Index: 99\r\nContent-Length: {out_frame_bytes}\r\nConnection: close\r\n\r\n",
            resp2.auth_token
        );
        oob_conn.write_all(oob_req.as_bytes()).unwrap();
        let mut oob_resp = Vec::new();
        oob_conn.read_to_end(&mut oob_resp).unwrap();
        assert!(std::str::from_utf8(&oob_resp)
            .unwrap()
            .starts_with("HTTP/1.1 400 Bad Request"));

        let cancel_started = Instant::now();
        manager.cancel_session(&resp2.export_id).unwrap();
        assert!(
            cancel_started.elapsed() < Duration::from_millis(1000),
            "cancel_session 耗时超出 1000ms: {:?}",
            cancel_started.elapsed()
        );
        assert!(!build_temp_export_path(&out_cancel, ExportFormat::Mp4H264).exists());
        assert!(!out_cancel.exists());
        assert!(TcpStream::connect(("127.0.0.1", resp2.frame_stream_port)).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn locked_output_file_returns_output_file_locked_without_truncating_or_temp_residue() {
        use crate::project::storage::{
            build_initial_project, save_project_atomic, InitialProjectParams, PROJECT_FILE_NAME,
            RAW_VIDEO_NAME, SYS_AUDIO_NAME,
        };

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "xstudio-lock-precheck-{nanos}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let video_path = dir.join(RAW_VIDEO_NAME);
        let sys_audio_path = dir.join(SYS_AUDIO_NAME);
        std::fs::write(&video_path, b"dummy-video").unwrap();
        std::fs::write(&sys_audio_path, b"dummy-audio").unwrap();

        let project = build_initial_project(InitialProjectParams {
            project_id: "lock-test".into(),
            title: "Lock Test".into(),
            width: 1920,
            height: 1080,
            fps: 30,
            duration_sec: 1.0,
            has_system_audio: true,
            has_mic_audio: false,
        });
        let project_file = dir.join(PROJECT_FILE_NAME);
        save_project_atomic(&project_file, &project).unwrap();

        let sentinel = b"EXISTING_USER_MEDIA_CONTENT";
        let locked_mp4 = dir.join("locked_out.mp4");
        let locked_m4a = dir.join("locked_out.m4a");
        std::fs::write(&locked_mp4, sentinel).unwrap();
        std::fs::write(&locked_m4a, sentinel).unwrap();

        let manager = ExportManager::default();
        let cache = EncoderProbeCache::default();

        {
            // 持有 Windows 真实独占句柄锁（share_mode(0)）
            let _mp4_lock = OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(&locked_mp4)
                .unwrap();
            let _m4a_lock = OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(&locked_m4a)
                .unwrap();

            // 1. save_raw_recording_to_mp4 预检返回 OutputFileLocked 且无 .part.mp4 残留
            let raw_err = save_raw_recording_to_mp4(&project_file, &locked_mp4).unwrap_err();
            assert_eq!(raw_err.code, AppErrorCode::OutputFileLocked);
            assert!(!build_temp_export_path(&locked_mp4, ExportFormat::Mp4H264).exists());

            // 2. start_export_session (mp4_h264) 预检返回 OutputFileLocked 且无 .part.mp4 残留
            let req_h264 = StartExportRequest {
                project_file_path: project_file.to_string_lossy().into_owned(),
                output_path: locked_mp4.to_string_lossy().into_owned(),
                width: 1920,
                height: 1080,
                fps: 30,
                format: ExportFormat::Mp4H264,
                total_frames: 30,
                clips: project.clips.clone(),
                audio_mix: project.audio_mix.clone(),
                appearance: None,
                cursor: None,
                zooms: None,
                use_native_gpu: None,
            };
            let h264_err = manager
                .start_session_with_emitter(&cache, req_h264, Arc::new(|_| {}))
                .unwrap_err();
            assert_eq!(h264_err.code, AppErrorCode::OutputFileLocked);
            assert!(!build_temp_export_path(&locked_mp4, ExportFormat::Mp4H264).exists());

            // 3. start_export_session (mp4_hevc) 预检返回 OutputFileLocked 且无 .part.mp4 残留
            let req_hevc = StartExportRequest {
                project_file_path: project_file.to_string_lossy().into_owned(),
                output_path: locked_mp4.to_string_lossy().into_owned(),
                width: 1920,
                height: 1080,
                fps: 30,
                format: ExportFormat::Mp4Hevc,
                total_frames: 30,
                clips: project.clips.clone(),
                audio_mix: project.audio_mix.clone(),
                appearance: None,
                cursor: None,
                zooms: None,
                use_native_gpu: None,
            };
            let hevc_err = manager
                .start_session_with_emitter(&cache, req_hevc, Arc::new(|_| {}))
                .unwrap_err();
            assert_eq!(hevc_err.code, AppErrorCode::OutputFileLocked);
            assert!(!build_temp_export_path(&locked_mp4, ExportFormat::Mp4Hevc).exists());

            // 4. start_export_session (m4a_audio) 预检返回 OutputFileLocked 且无 .part.m4a 残留
            let req_m4a = StartExportRequest {
                project_file_path: project_file.to_string_lossy().into_owned(),
                output_path: locked_m4a.to_string_lossy().into_owned(),
                width: 0,
                height: 0,
                fps: 30,
                format: ExportFormat::M4aAudio,
                total_frames: 0,
                clips: project.clips.clone(),
                audio_mix: project.audio_mix.clone(),
                appearance: None,
                cursor: None,
                zooms: None,
                use_native_gpu: None,
            };
            let m4a_err = manager
                .start_session_with_emitter(&cache, req_m4a, Arc::new(|_| {}))
                .unwrap_err();
            assert_eq!(m4a_err.code, AppErrorCode::OutputFileLocked);
            assert!(!build_temp_export_path(&locked_m4a, ExportFormat::M4aAudio).exists());
        }

        // 释放锁后，原文件内容完好无损，且未锁定预检也不会截断原文件
        assert_eq!(std::fs::read(&locked_mp4).unwrap(), sentinel);
        assert_eq!(std::fs::read(&locked_m4a).unwrap(), sentinel);
        check_output_file_writable(&locked_mp4).unwrap();
        check_output_file_writable(&locked_m4a).unwrap();
        assert_eq!(std::fs::read(&locked_mp4).unwrap(), sentinel);
        assert_eq!(std::fs::read(&locked_m4a).unwrap(), sentinel);

        // 不存在的新目标文件预检通过且不留探测残余文件
        let fresh_out = dir.join("fresh_export.mp4");
        check_output_file_writable(&fresh_out).unwrap();
        assert!(!fresh_out.exists());
        let has_probe_leftover = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(".xstudio_write_probe_"));
        assert!(!has_probe_leftover);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_early_fallback_replays_h264_and_hevc_cleans_part_file_and_releases_cache() {
        struct MockExportSink {
            name: String,
            fail_on_write_index: Option<usize>,
            writes: usize,
            part_path: PathBuf,
            recorded: Arc<Mutex<Vec<(String, Vec<u8>)>>>,
            aborted: Arc<Mutex<Vec<String>>>,
        }

        impl ExportEncoderSink for MockExportSink {
            fn encoder_name(&self) -> &str {
                &self.name
            }

            fn write_frame(&mut self, frame_bytes: &[u8]) -> Result<(), String> {
                let idx = self.writes;
                self.writes += 1;
                if self.fail_on_write_index == Some(idx) {
                    return Err(format!("injected export fail on {} frame {}", self.name, idx));
                }
                let _ = std::fs::write(&self.part_path, frame_bytes);
                self.recorded
                    .lock()
                    .push((self.name.clone(), frame_bytes.to_vec()));
                Ok(())
            }

            fn flush_and_close(&mut self) {}

            fn abort_and_cleanup(&mut self) {
                self.aborted.lock().push(self.name.clone());
                remove_temp_file_with_retry(&self.part_path);
            }
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let part_path = std::env::temp_dir().join(format!(
            "xstudio-fallback-test-{nanos}-{}.mp4.part.mp4",
            std::process::id()
        ));

        let recorded = Arc::new(Mutex::new(Vec::new()));
        let aborted = Arc::new(Mutex::new(Vec::new()));
        let cancel = AtomicBool::new(false);

        let initial = Box::new(MockExportSink {
            name: "h264_nvenc".into(),
            fail_on_write_index: Some(2),
            writes: 0,
            part_path: part_path.clone(),
            recorded: recorded.clone(),
            aborted: aborted.clone(),
        });

        let rec_clone = recorded.clone();
        let abort_clone = aborted.clone();
        let part_clone = part_path.clone();
        let mut feeder = ExportEarlyFallbackFeeder::new(
            vec!["h264_nvenc".into(), "libx264".into()],
            0,
            initial,
            move |next_name| {
                // 确认旧 .part.mp4 已被清理，再启动新编码器
                assert!(!part_clone.exists(), "切换新编码器前旧 .part.mp4 必须已清理");
                Ok(Box::new(MockExportSink {
                    name: next_name.to_string(),
                    fail_on_write_index: Some(5),
                    writes: 0,
                    part_path: part_clone.clone(),
                    recorded: rec_clone.clone(),
                    aborted: abort_clone.clone(),
                }) as Box<dyn ExportEncoderSink>)
            },
        );

        assert!(!feeder.write_frame(&[0; 8], &cancel).unwrap());
        assert!(!feeder.write_frame(&[1; 8], &cancel).unwrap());
        assert!(
            feeder.write_frame(&[2; 8], &cancel).unwrap(),
            "第 3 帧硬编失败应触发回退并返回 switched=true"
        );
        assert_eq!(feeder.active_encoder(), "libx264");
        assert_eq!(*aborted.lock(), vec!["h264_nvenc".to_string()]);

        assert!(!feeder.write_frame(&[3; 8], &cancel).unwrap());
        assert!(!feeder.write_frame(&[4; 8], &cancel).unwrap());
        assert_eq!(feeder.early_cache_len(), 0, "超过 5 帧后必须释放早帧缓存");

        let replayed: Vec<u8> = recorded
            .lock()
            .iter()
            .filter(|(enc, _)| enc == "libx264")
            .map(|(_, data)| data[0])
            .collect();
        assert_eq!(replayed, vec![0, 1, 2, 3, 4]);

        // 超过第 5 帧失败绝不触发重跑
        assert!(feeder.write_frame(&[5; 8], &cancel).is_err());

        // 用户主动取消时绝不触发回退重跑
        let cancel_aborted = Arc::new(Mutex::new(Vec::new()));
        let cancel_flag = AtomicBool::new(true);
        let mut cancelled_feeder = ExportEarlyFallbackFeeder::new(
            vec!["hevc_nvenc".into(), "libx265".into()],
            0,
            Box::new(MockExportSink {
                name: "hevc_nvenc".into(),
                fail_on_write_index: Some(0),
                writes: 0,
                part_path: part_path.clone(),
                recorded: recorded.clone(),
                aborted: cancel_aborted.clone(),
            }),
            |_| panic!("用户取消时绝不允许拉起回退编码器"),
        );
        assert!(cancelled_feeder.write_frame(&[0; 8], &cancel_flag).is_err());

        // 验证 HEVC 回退链与 -tag:v hvc1 参数不丢失
        let hevc_report = crate::commands::export_cmd::HardwareEncoderReport {
            h264: vec!["h264_nvenc".into(), "libx264".into()],
            hevc: vec!["hevc_nvenc".into(), "libx265".into()],
            preferred_h264: "h264_nvenc".into(),
            preferred_hevc: "hevc_nvenc".into(),
        };
        let hevc_chain =
            build_export_encoder_fallback_chain(&hevc_report, ExportFormat::Mp4Hevc).unwrap();
        assert_eq!(hevc_chain, vec!["hevc_nvenc", "libx265"]);
        for enc in &hevc_chain {
            let args = build_export_ffmpeg_args(1920, 1080, 60, enc, None, &part_path);
            assert!(
                args.windows(2).any(|w| w == ["-tag:v", "hvc1"]),
                "HEVC 回退编码器 {enc} 必须携带 -tag:v hvc1"
            );
        }

        remove_temp_file_with_retry(&part_path);
    }
}

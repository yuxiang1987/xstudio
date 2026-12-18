use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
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
use crate::media::hw_probe::{encoder_export_args, EncoderProbeCache};
use crate::project::schema::{ExportFormat, ProjectSchema, TimelineClip};
use crate::project::storage::resolve_project_dir;

const EVENT_EXPORT_PROGRESS: &str = "export://progress";
const MAX_P1_WIDTH: u32 = 1920;
const MAX_P1_HEIGHT: u32 = 1080;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100); // 10Hz
const AUTH_TOKEN_LEN: usize = 32;
const STREAM_IO_TIMEOUT: Duration = Duration::from_millis(200);
const CHANNEL_POLL_TIMEOUT: Duration = Duration::from_millis(50);
const MAX_HTTP_HEADER_BYTES: usize = 8192;
const MAX_IN_FLIGHT: usize = 2;
const FRAME_POOL_SIZE: usize = MAX_IN_FLIGHT + 2;
const REORDER_WINDOW: u64 = FRAME_POOL_SIZE as u64;
const CORS_HEADERS: &str = "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: X-Auth-Token, Content-Type, X-Frame-Index\r\nAccess-Control-Max-Age: 600\r\n";

static EXPORT_SEQ: AtomicU64 = AtomicU64::new(1);

type ProgressEmitter = Arc<dyn Fn(ExportProgressPayload) + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportProgressPayload {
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
    decode_width: u32,
    decode_height: u32,
}

fn generate_auth_token(seq: u64) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = u128::from(std::process::id());
    let mixed_hi = (nanos ^ (pid << 64)).wrapping_mul(0x9E37_79B9_7F4A_7C15_9E37_79B9_7F4A_7C15);
    let mixed_lo = (u128::from(seq) ^ nanos.rotate_left(37))
        .wrapping_mul(0xBF58_476D_1CE4_E5B9_94D0_49BB_1331_11EB);
    format!("{:016x}{:016x}", mixed_hi as u64, mixed_lo as u64)
}

pub fn build_temp_export_path(output_path: &Path) -> PathBuf {
    let mut os = output_path.as_os_str().to_os_string();
    os.push(".part.mp4");
    PathBuf::from(os)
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

pub fn build_export_ffmpeg_args(
    width: u32,
    height: u32,
    fps: u32,
    encoder: &str,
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
        "-c:v".to_string(),
        encoder.to_string(),
    ];
    args.extend(encoder_export_args(encoder).iter().map(|s| (*s).to_string()));
    args.extend([
        "-pix_fmt".to_string(),
        "yuv420p".to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        "-y".to_string(),
        temp_output_path.to_string_lossy().into_owned(),
    ]);
    args
}

fn validate_p1_export_request(request: &StartExportRequest) -> Result<(), AppError> {
    if request.format != ExportFormat::Mp4H264 {
        return Err(AppError::not_implemented(
            "start_export_session(only mp4_h264 in P1-T2)",
        ));
    }
    if request.width == 0
        || request.height == 0
        || request.width % 2 != 0
        || request.height % 2 != 0
    {
        return Err(AppError {
            code: AppErrorCode::InvalidRegionBounds,
            message: "导出分辨率必须为正偶数像素".into(),
            detail: Some(format!("{}x{}", request.width, request.height)),
        });
    }
    if request.width > MAX_P1_WIDTH || request.height > MAX_P1_HEIGHT {
        return Err(AppError::not_implemented(
            "start_export_session(2K/4K export reserved for P3-T4)",
        ));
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

fn resolve_export_source_media(
    project_file_path: &Path,
    out_w: u32,
    out_h: u32,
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
    if !video_path.is_file() {
        return Err(AppError {
            code: AppErrorCode::ProjectIoError,
            message: "找不到导出源视频文件".into(),
            detail: Some(video_path.display().to_string()),
        });
    }
    let (decode_width, decode_height) = compute_decode_dimensions(
        project.source_media.width,
        project.source_media.height,
        out_w,
        out_h,
    );
    Ok(ExportSourceMedia {
        video_path,
        decode_width,
        decode_height,
    })
}

fn is_frame_index_in_window(frame_index: u64, next_expected: u64, total_frames: u64) -> bool {
    frame_index >= next_expected
        && frame_index < total_frames
        && frame_index < next_expected.saturating_add(REORDER_WINDOW)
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
                if pending.is_empty() && finish_flag.load(Ordering::Acquire) {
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
}

fn write_source_stream_head(stream: &mut impl Write, content_length: u64) -> std::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 200 OK\r\n{CORS_HEADERS}Content-Type: application/octet-stream\r\nContent-Length: {content_length}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(resp.as_bytes())
}

fn terminate_child_slot(slot: &Mutex<Option<Child>>) {
    if let Some(mut child) = slot.lock().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[derive(Clone)]
struct SharedExportContext {
    ffmpeg_bin: PathBuf,
    source_video: PathBuf,
    decode_width: u32,
    decode_height: u32,
    fps: u32,
    frame_bytes: usize,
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

    let mut frame_buf = vec![0u8; decode_frame_bytes];
    let mut last_frame = vec![0u8; decode_frame_bytes];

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
                if !hit_eof {
                    last_frame.copy_from_slice(&frame_buf);
                }
            }

            let payload = if hit_eof { &last_frame } else { &frame_buf };
            if let Err(err) =
                write_all_cancellable(stream, payload, &ctx.cancel_flag, &ctx.finish_flag)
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
        Ok(false) => return,
        Err(err) => {
            if !ctx.cancel_flag.load(Ordering::Acquire) && !ctx.finish_flag.load(Ordering::Acquire) {
                ctx.record_error(err);
            }
            return;
        }
    }

    let is_http = &prefix == b"POST" || &prefix == b"OPTI" || &prefix == b"GET ";
    if is_http {
        let mut pending = prefix.to_vec();
        loop {
            if ctx.cancel_flag.load(Ordering::Acquire) || ctx.done_flag.load(Ordering::Acquire) {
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
                    if !ctx.cancel_flag.load(Ordering::Acquire)
                        && !ctx.finish_flag.load(Ordering::Acquire)
                    {
                        ctx.record_error(err);
                    }
                    break;
                }
            };

            if head.method == "OPTIONS" {
                write_http_response(&mut stream, "204 No Content", head.keep_alive);
                if !head.keep_alive {
                    break;
                }
                continue;
            }

            let expected_str = std::str::from_utf8(&ctx.expected_token).ok();

            if head.method == "GET" && head.path == "/source-stream" {
                if head.auth_token.as_deref() != expected_str {
                    write_http_response(&mut stream, "403 Forbidden", false);
                    ctx.record_error("导出鉴权令牌校验失败".into());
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
            if head.auth_token.as_deref() != expected_str {
                write_http_response(&mut stream, "403 Forbidden", false);
                ctx.record_error("导出鉴权令牌校验失败".into());
                break;
            }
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
            if !is_frame_index_in_window(frame_index, next_expected, ctx.total_frames) {
                write_http_response(&mut stream, "400 Bad Request", false);
                ctx.record_error(format!(
                    "导出帧序号越界: frame_index={frame_index}, 期望窗口=[{next_expected}, {})",
                    next_expected
                        .saturating_add(REORDER_WINDOW)
                        .min(ctx.total_frames)
                ));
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
        Ok(false) => {
            ctx.record_error("导出鉴权令牌未发送即断开".into());
            return;
        }
        Err(err) => {
            if !ctx.cancel_flag.load(Ordering::Acquire) {
                ctx.record_error(err);
            }
            return;
        }
    }
    if token_buf.as_slice() != ctx.expected_token.as_slice() {
        ctx.record_error("导出鉴权令牌校验失败".into());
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

struct ActiveExportSession {
    port: u16,
    output_path: PathBuf,
    temp_path: PathBuf,
    cancel_flag: Arc<AtomicBool>,
    finish_flag: Arc<AtomicBool>,
    error_slot: Arc<Mutex<Option<String>>>,
    active_streams: Arc<Mutex<HashMap<u64, TcpStream>>>,
    encoder_child: Arc<Mutex<Option<Child>>>,
    decoder_child: Arc<Mutex<Option<Child>>>,
    conn_handles: Arc<Mutex<Vec<JoinHandle<()>>>>,
    accept_thread: Option<JoinHandle<()>>,
    writer_thread: Option<JoinHandle<Result<u64, String>>>,
}

impl ActiveExportSession {
    fn wake_listener(&self) {
        let _ = TcpStream::connect(("127.0.0.1", self.port));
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

/// 基础 1080p H.264 离线导出会话管理器，由 Tauri `app.manage` 托管。
#[derive(Default)]
pub struct ExportManager {
    sessions: Mutex<HashMap<String, ActiveExportSession>>,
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

    fn start_session_with_emitter(
        &self,
        probe_cache: &EncoderProbeCache,
        request: StartExportRequest,
        emitter: ProgressEmitter,
    ) -> Result<StartExportResponse, AppError> {
        validate_p1_export_request(&request)?;

        let source_media = resolve_export_source_media(
            Path::new(&request.project_file_path),
            request.width,
            request.height,
        )?;
        let decode_segments = Arc::new(plan_clip_decode_segments(
            &request.clips,
            request.fps,
            request.total_frames,
        ));

        let ffmpeg_bin = resolve_media_binary("ffmpeg")?;
        let selected_encoder = probe_cache
            .get_or_probe(false)
            .map(|r| r.preferred_h264)
            .unwrap_or_else(|_| "libx264".to_string());
        let selected_encoder = if selected_encoder.trim().is_empty() {
            "libx264".to_string()
        } else {
            selected_encoder
        };

        let output_path = PathBuf::from(&request.output_path);
        if let Some(parent) = output_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|err| AppError {
                code: AppErrorCode::ProjectIoError,
                message: "创建导出目标目录失败".into(),
                detail: Some(format!("{}: {err}", parent.display())),
            })?;
        }
        let temp_path = build_temp_export_path(&output_path);

        let args = build_export_ffmpeg_args(
            request.width,
            request.height,
            request.fps,
            &selected_encoder,
            &temp_path,
        );
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut child = spawn_media_command(
            &ffmpeg_bin,
            &arg_refs,
            Stdio::piped(),
            Stdio::null(),
            Stdio::null(),
        )
        .map_err(|err| AppError {
            code: AppErrorCode::EncoderInitFailed,
            message: "启动导出 FFmpeg 子进程失败".into(),
            detail: Some(err),
        })?;

        let Some(mut stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(AppError {
                code: AppErrorCode::EncoderInitFailed,
                message: "无法获取导出 FFmpeg stdin 句柄".into(),
                detail: None,
            });
        };

        let listener = match TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(err) => {
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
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
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法读取导出帧流监听端口".into(),
                    detail: Some(err.to_string()),
                });
            }
        };
        if let Err(err) = listener.set_nonblocking(true) {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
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

        let (pool_tx, pool_rx) = bounded::<Vec<u8>>(FRAME_POOL_SIZE);
        for _ in 0..FRAME_POOL_SIZE {
            let _ = pool_tx.send(vec![0u8; frame_bytes]);
        }
        let (frame_tx, frame_rx) = bounded::<(u64, Vec<u8>)>(MAX_IN_FLIGHT);

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let finish_flag = Arc::new(AtomicBool::new(false));
        let done_flag = Arc::new(AtomicBool::new(false));
        let next_expected_frame = Arc::new(AtomicU64::new(0));
        let error_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let active_streams: Arc<Mutex<HashMap<u64, TcpStream>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let encoder_child = Arc::new(Mutex::new(Some(child)));
        let decoder_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let conn_handles: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));

        let writer_cancel = cancel_flag.clone();
        let writer_done = done_flag.clone();
        let writer_next = next_expected_frame.clone();
        let writer_pool_tx = pool_tx.clone();
        let writer_error_slot = error_slot.clone();
        let writer_export_id = export_id.clone();
        let writer_encoder = selected_encoder.clone();

        let writer_thread = thread::Builder::new()
            .name(format!("xstudio-export-writer-{seq}"))
            .spawn(move || -> Result<u64, String> {
                let mut pending: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
                let mut encoded_frames = 0u64;
                let started = Instant::now();
                let mut last_progress = started;

                let mut emit_progress = |frames: u64| {
                    let now = Instant::now();
                    if now.saturating_duration_since(last_progress) >= PROGRESS_INTERVAL
                        || frames == total_frames
                    {
                        last_progress = now;
                        let elapsed = now
                            .saturating_duration_since(started)
                            .as_secs_f64()
                            .max(0.001);
                        emitter(ExportProgressPayload {
                            export_id: writer_export_id.clone(),
                            encoded_frames: frames,
                            total_frames,
                            percent: (frames as f64 / total_frames as f64 * 100.0).clamp(0.0, 100.0),
                            speed_fps: frames as f64 / elapsed,
                            active_encoder: writer_encoder.clone(),
                        });
                    }
                };

                while encoded_frames < total_frames {
                    if writer_cancel.load(Ordering::Acquire) {
                        drop(stdin);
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
                                if let Err(err) = stdin.write_all(&next_buf) {
                                    let _ = writer_pool_tx.try_send(next_buf);
                                    drop(stdin);
                                    let msg = format!("写入导出 FFmpeg stdin 失败: {err}");
                                    let mut guard = writer_error_slot.lock();
                                    if guard.is_none() {
                                        *guard = Some(msg.clone());
                                    }
                                    writer_cancel.store(true, Ordering::Release);
                                    return Err(msg);
                                }
                                let _ = writer_pool_tx.try_send(next_buf);
                                encoded_frames += 1;
                                writer_next.store(encoded_frames, Ordering::Release);
                                emit_progress(encoded_frames);
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }

                writer_done.store(true, Ordering::Release);
                let _ = stdin.flush();
                drop(stdin);
                Ok(encoded_frames)
            })
            .map_err(|err| {
                terminate_child_slot(&encoder_child);
                AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法启动导出编码写入线程".into(),
                    detail: Some(err.to_string()),
                }
            })?;

        let shared_ctx = SharedExportContext {
            ffmpeg_bin,
            source_video: source_media.video_path,
            decode_width: source_media.decode_width,
            decode_height: source_media.decode_height,
            fps: request.fps.max(1),
            frame_bytes,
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
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法启动导出帧监听线程".into(),
                    detail: Some(err.to_string()),
                });
            }
        };

        self.sessions.lock().insert(
            export_id.clone(),
            ActiveExportSession {
                port,
                output_path,
                temp_path,
                cancel_flag,
                finish_flag,
                error_slot,
                active_streams,
                encoder_child,
                decoder_child,
                conn_handles,
                accept_thread: Some(accept_thread),
                writer_thread: Some(writer_thread),
            },
        );

        Ok(StartExportResponse {
            export_id,
            frame_stream_port: port,
            auth_token,
            selected_encoder,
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

        session.finish_flag.store(true, Ordering::Release);
        session.wake_listener();

        if let Some(h) = session.accept_thread.take() {
            let _ = h.join();
        }
        session.terminate_decoder();
        session.shutdown_all_streams();
        session.join_all_connections();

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

        let status = session
            .encoder_child
            .lock()
            .take()
            .map(|mut c| c.wait())
            .transpose()
            .map_err(|err| {
                let _ = std::fs::remove_file(&session.temp_path);
                AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "等待导出 FFmpeg 进程退出失败".into(),
                    detail: Some(err.to_string()),
                }
            })?;

        if let Some(st) = status {
            if !st.success() {
                let _ = std::fs::remove_file(&session.temp_path);
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: format!("导出 FFmpeg 异常退出（退出码 {:?}）", st.code()),
                    detail: None,
                });
            }
        }

        if let Err(err) = std::fs::rename(&session.temp_path, &session.output_path) {
            let _ = std::fs::remove_file(&session.temp_path);
            return Err(AppError {
                code: AppErrorCode::ProjectIoError,
                message: "原子替换导出目标文件失败".into(),
                detail: Some(err.to_string()),
            });
        }

        let file_size_bytes = std::fs::metadata(&session.output_path)
            .map(|m| m.len())
            .unwrap_or(0);

        Ok(SavedFileResponse {
            output_path: session.output_path.to_string_lossy().into_owned(),
            file_size_bytes,
        })
    }

    pub fn cancel_session(&self, export_id: &str) -> Result<(), AppError> {
        let mut session = self.sessions.lock().remove(export_id).ok_or_else(|| AppError {
            code: AppErrorCode::InvalidStateTransition,
            message: format!("未找到活跃的导出会话: {export_id}"),
            detail: None,
        })?;

        // 先置取消标志并终止编码/解码子进程以打破 stdin/stdout 阻塞，再关闭连接与 join 线程。
        session.cancel_flag.store(true, Ordering::Release);
        session.terminate_decoder();
        session.terminate_encoder();
        session.wake_listener();
        session.shutdown_all_streams();

        if let Some(h) = session.accept_thread.take() {
            let _ = h.join();
        }
        session.join_all_connections();
        if let Some(h) = session.writer_thread.take() {
            let _ = h.join();
        }
        let _ = std::fs::remove_file(&session.temp_path);
        Ok(())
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
        }
    }

    #[test]
    fn validate_p1_export_allows_1080p_h264_and_rejects_out_of_scope() {
        assert!(validate_p1_export_request(&sample_request(1920, 1080, ExportFormat::Mp4H264)).is_ok());
        assert!(validate_p1_export_request(&sample_request(2560, 1440, ExportFormat::Mp4H264)).is_err());
        assert!(validate_p1_export_request(&sample_request(1920, 1080, ExportFormat::Mp4Hevc)).is_err());
        assert!(validate_p1_export_request(&sample_request(1920, 1080, ExportFormat::M4aAudio)).is_err());
        assert_eq!(
            validate_p1_export_request(&sample_request(1921, 1080, ExportFormat::Mp4H264))
                .unwrap_err()
                .code,
            AppErrorCode::InvalidRegionBounds
        );
    }

    #[test]
    fn temp_export_path_and_auth_token_format() {
        let part = build_temp_export_path(Path::new(r"C:\tmp\demo.mp4"));
        assert!(part.to_string_lossy().ends_with("demo.mp4.part.mp4"));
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
        assert!(is_frame_index_in_window(0, 0, 10));
        assert!(is_frame_index_in_window(REORDER_WINDOW - 1, 0, 10));
        assert!(!is_frame_index_in_window(REORDER_WINDOW, 0, 10));
        assert!(!is_frame_index_in_window(1, 2, 10));
        assert!(!is_frame_index_in_window(10, 8, 10));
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
            markers: Vec::new(),
        });
        save_project_atomic(&project_file, &project).unwrap();

        let manager = ExportManager::default();
        let cache = EncoderProbeCache::default();
        let out_mp4 = dir.join("out.mp4");
        let req = StartExportRequest {
            project_file_path: project_file.to_string_lossy().into_owned(),
            output_path: out_mp4.to_string_lossy().into_owned(),
            width: 64,
            height: 64,
            fps: 30,
            format: ExportFormat::Mp4H264,
            total_frames: 2,
            clips: project.clips.clone(),
            audio_mix: AudioMixConfig {
                system_volume: 100.0,
                mic_volume: 100.0,
                ducking_enabled: false,
            },
        };

        let resp = manager
            .start_session_with_emitter(&cache, req, Arc::new(|_| {}))
            .expect("start_session should succeed");
        assert_eq!(resp.decode_width, 64);
        assert_eq!(resp.decode_height, 64);

        let frame_bytes = 64 * 64 * 4;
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
        assert_eq!(raw_resp.len() - (head_end + 4), frame_bytes * 2);

        // 2. Second /source-stream must return 409 Conflict
        let mut src_conn2 = TcpStream::connect(("127.0.0.1", resp.frame_stream_port)).unwrap();
        src_conn2.write_all(get_req.as_bytes()).unwrap();
        let mut raw_resp2 = Vec::new();
        src_conn2.read_to_end(&mut raw_resp2).unwrap();
        assert!(std::str::from_utf8(&raw_resp2)
            .unwrap()
            .starts_with("HTTP/1.1 409 Conflict"));

        // 3. POST frame 1 before frame 0 (out-of-order within reorder window)
        let frame_payload = vec![0x80u8; frame_bytes];
        for idx in [1u64, 0u64] {
            let mut c = TcpStream::connect(("127.0.0.1", resp.frame_stream_port)).unwrap();
            let post_head = format!(
                "POST /frame HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Auth-Token: {}\r\nX-Frame-Index: {idx}\r\nContent-Length: {frame_bytes}\r\nConnection: close\r\n\r\n",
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
        assert!(!build_temp_export_path(&out_mp4).exists());

        // 4. Test 403 rejection & cancel cleanup of .part.mp4
        let out_cancel = dir.join("cancel.mp4");
        let req2 = StartExportRequest {
            project_file_path: project_file.to_string_lossy().into_owned(),
            output_path: out_cancel.to_string_lossy().into_owned(),
            width: 64,
            height: 64,
            fps: 30,
            format: ExportFormat::Mp4H264,
            total_frames: 2,
            clips: project.clips,
            audio_mix: AudioMixConfig {
                system_volume: 100.0,
                mic_volume: 100.0,
                ducking_enabled: false,
            },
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

        manager.cancel_session(&resp2.export_id).unwrap();
        assert!(!build_temp_export_path(&out_cancel).exists());
        assert!(!out_cancel.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

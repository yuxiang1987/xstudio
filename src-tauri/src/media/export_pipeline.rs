use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::commands::error::{AppError, AppErrorCode};
use crate::commands::export_cmd::{StartExportRequest, StartExportResponse};
use crate::commands::project_cmd::SavedFileResponse;
use crate::media::ffmpeg_cmd::{resolve_media_binary, spawn_media_command};
use crate::media::hw_probe::{encoder_export_args, EncoderProbeCache};
use crate::project::schema::ExportFormat;

const EVENT_EXPORT_PROGRESS: &str = "export://progress";
const MAX_P1_WIDTH: u32 = 1920;
const MAX_P1_HEIGHT: u32 = 1080;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100); // 10Hz
const AUTH_TOKEN_LEN: usize = 32;
const STREAM_READ_TIMEOUT: Duration = Duration::from_millis(200);

static EXPORT_SEQ: AtomicU64 = AtomicU64::new(1);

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

/// 支持取消标志的 `read_exact`：超时后检查 `cancel_flag` 并继续读取剩余字节。
/// 返回 `Ok(true)` 表示读满 `buf`，`Ok(false)` 表示在读取 0 字节前遇到正常 EOF。
fn read_exact_cancellable(
    stream: &mut impl Read,
    buf: &mut [u8],
    cancel_flag: &AtomicBool,
) -> Result<bool, String> {
    let mut offset = 0usize;
    while offset < buf.len() {
        if cancel_flag.load(Ordering::Acquire) {
            return Err("导出已取消".into());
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
                return Err(format!("读取导出帧流失败: {err}"));
            }
        }
    }
    Ok(true)
}

struct ActiveExportSession {
    port: u16,
    output_path: PathBuf,
    temp_path: PathBuf,
    cancel_flag: Arc<AtomicBool>,
    accepted: Arc<AtomicBool>,
    stream: Arc<Mutex<Option<TcpStream>>>,
    child: Arc<Mutex<Option<Child>>>,
    worker: Option<JoinHandle<Result<u64, String>>>,
}

impl ActiveExportSession {
    fn wake_listener(&self) {
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }

    fn shutdown_stream(&self) {
        if let Some(stream) = self.stream.lock().take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn terminate_child(&self) {
        if let Some(mut child) = self.child.lock().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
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
        validate_p1_export_request(&request)?;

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

        let seq = EXPORT_SEQ.fetch_add(1, Ordering::Relaxed);
        let export_id = format!("exp-{seq}");
        let auth_token = generate_auth_token(seq);
        let expected_token = auth_token.as_bytes().to_vec();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_for_worker = cancel_flag.clone();
        let accepted = Arc::new(AtomicBool::new(false));
        let accepted_for_worker = accepted.clone();
        let stream_arc = Arc::new(Mutex::new(None));
        let stream_for_worker = stream_arc.clone();
        let child_arc = Arc::new(Mutex::new(Some(child)));
        let frame_bytes = (request.width as usize)
            .saturating_mul(request.height as usize)
            .saturating_mul(4);
        let total_frames = request.total_frames;
        let export_id_clone = export_id.clone();
        let encoder_clone = selected_encoder.clone();

        let worker = thread::Builder::new()
            .name(format!("xstudio-export-{seq}"))
            .spawn(move || -> Result<u64, String> {
                let (mut stream, _) = listener
                    .accept()
                    .map_err(|err| format!("等待导出帧流连接失败: {err}"))?;
                accepted_for_worker.store(true, Ordering::Release);
                if cancel_for_worker.load(Ordering::Acquire) {
                    drop(stdin);
                    return Err("导出已取消".into());
                }
                let _ = stream.set_read_timeout(Some(STREAM_READ_TIMEOUT));
                if let Ok(cloned) = stream.try_clone() {
                    *stream_for_worker.lock() = Some(cloned);
                }

                let mut token_buf = [0u8; AUTH_TOKEN_LEN];
                if !read_exact_cancellable(&mut stream, &mut token_buf, &cancel_for_worker)? {
                    drop(stdin);
                    return Err("导出鉴权令牌未发送即断开".into());
                }
                if token_buf.as_slice() != expected_token.as_slice() {
                    drop(stdin);
                    return Err("导出鉴权令牌校验失败".into());
                }

                let mut frame_buf = vec![0u8; frame_bytes];
                let mut encoded_frames = 0u64;
                let started = Instant::now();
                let mut last_progress = started;

                while encoded_frames < total_frames {
                    if !read_exact_cancellable(&mut stream, &mut frame_buf, &cancel_for_worker)? {
                        break;
                    }
                    if let Err(err) = stdin.write_all(&frame_buf) {
                        drop(stdin);
                        return Err(format!("写入导出 FFmpeg stdin 失败: {err}"));
                    }
                    let _ = stream.write_all(&[0x01]);
                    encoded_frames += 1;

                    let now = Instant::now();
                    if now.saturating_duration_since(last_progress) >= PROGRESS_INTERVAL
                        || encoded_frames == total_frames
                    {
                        last_progress = now;
                        let elapsed = now.saturating_duration_since(started).as_secs_f64().max(0.001);
                        let _ = app.emit(
                            EVENT_EXPORT_PROGRESS,
                            ExportProgressPayload {
                                export_id: export_id_clone.clone(),
                                encoded_frames,
                                total_frames,
                                percent: (encoded_frames as f64 / total_frames as f64 * 100.0)
                                    .clamp(0.0, 100.0),
                                speed_fps: encoded_frames as f64 / elapsed,
                                active_encoder: encoder_clone.clone(),
                            },
                        );
                    }
                }

                let _ = stdin.flush();
                drop(stdin);
                Ok(encoded_frames)
            })
            .map_err(|err| {
                if let Some(mut c) = child_arc.lock().take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法启动导出帧接收线程".into(),
                    detail: Some(err.to_string()),
                }
            })?;

        self.sessions.lock().insert(
            export_id.clone(),
            ActiveExportSession {
                port,
                output_path,
                temp_path,
                cancel_flag,
                accepted,
                stream: stream_arc,
                child: child_arc,
                worker: Some(worker),
            },
        );

        Ok(StartExportResponse {
            export_id,
            frame_stream_port: port,
            auth_token,
            selected_encoder,
        })
    }

    pub fn finish_session(&self, export_id: &str) -> Result<SavedFileResponse, AppError> {
        let mut session = self.sessions.lock().remove(export_id).ok_or_else(|| AppError {
            code: AppErrorCode::InvalidStateTransition,
            message: format!("未找到活跃的导出会话: {export_id}"),
            detail: None,
        })?;

        if !session.accepted.load(Ordering::Acquire) {
            session.cancel_flag.store(true, Ordering::Release);
            session.wake_listener();
        }

        let worker_res = session
            .worker
            .take()
            .map(|h| {
                h.join()
                    .map_err(|_| "导出帧接收线程异常中止".to_string())
                    .and_then(|r| r)
            })
            .unwrap_or(Ok(0));

        if let Err(err) = worker_res {
            session.terminate_child();
            let _ = std::fs::remove_file(&session.temp_path);
            let code = if session.cancel_flag.load(Ordering::Acquire) {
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
            .child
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

        session.cancel_flag.store(true, Ordering::Release);
        session.wake_listener();
        session.shutdown_stream();
        session.terminate_child();
        if let Some(worker) = session.worker.take() {
            let _ = worker.join();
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
}

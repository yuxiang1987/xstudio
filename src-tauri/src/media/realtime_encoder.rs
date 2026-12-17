use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};

use crate::capture::wgc_session::CapturedFrame;
use crate::clock::RecordingClock;
use crate::commands::error::{AppError, AppErrorCode};
use crate::media::ffmpeg_cmd::{resolve_media_binary, spawn_media_command};

const FALLBACK_SOFTWARE_ENCODER: &str = "libx264";
const EARLY_FALLBACK_FRAME_LIMIT: u64 = 5;
const FEED_IDLE_SLEEP: Duration = Duration::from_millis(1);

/// 按 `docs/TDD.md:362` 计算当前单调时刻理论应写入的总视频帧数。
pub fn target_video_frames(pts_ns: u64, fps: u32) -> u64 {
    ((u128::from(pts_ns) * u128::from(fps)) / 1_000_000_000) as u64
}

/// 返回采集期实时编码器的质量与短 GOP 参数。
pub fn realtime_encoder_args(encoder: &str) -> &'static [&'static str] {
    match encoder {
        "h264_nvenc" => &[
            "-preset",
            "p1",
            "-tune",
            "ull",
            "-rc",
            "constqp",
            "-qp",
            "18",
            "-g",
            "30",
        ],
        "h264_qsv" => &["-preset", "veryfast", "-global_quality", "18", "-g", "30"],
        "h264_amf" => &[
            "-quality",
            "speed",
            "-rc",
            "cqp",
            "-qp_i",
            "18",
            "-qp_p",
            "18",
            "-g",
            "30",
        ],
        _ => &["-preset", "ultrafast", "-crf", "18", "-g", "30"],
    }
}

/// 构造按优先级去重的 H.264 编码器回退链，末尾保证包含 `libx264`。
pub fn build_encoder_fallback_chain(preferred: &str, available: &[String]) -> Vec<String> {
    let mut chain = Vec::new();
    let mut push_unique = |name: &str| {
        let trimmed = name.trim();
        if !trimmed.is_empty() && !chain.iter().any(|item| item == trimmed) {
            chain.push(trimmed.to_string());
        }
    };
    push_unique(preferred);
    for candidate in available {
        push_unique(candidate);
    }
    push_unique(FALLBACK_SOFTWARE_ENCODER);
    chain
}

pub fn build_realtime_ffmpeg_args(
    width: u32,
    height: u32,
    fps: u32,
    encoder: &str,
    output_path: &Path,
) -> Vec<String> {
    let size = format!("{width}x{height}");
    let fps_str = fps.max(1).to_string();
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        "bgra".to_string(),
        "-s".to_string(),
        size,
        "-r".to_string(),
        fps_str,
        "-i".to_string(),
        "pipe:0".to_string(),
        "-c:v".to_string(),
        encoder.to_string(),
    ];
    args.extend(
        realtime_encoder_args(encoder)
            .iter()
            .map(|s| (*s).to_string()),
    );
    args.extend([
        "-pix_fmt".to_string(),
        "yuv420p".to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        "-y".to_string(),
        output_path.to_string_lossy().into_owned(),
    ]);
    args
}

struct SpawnedEncoder {
    encoder_name: String,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
}

impl SpawnedEncoder {
    fn kill_and_wait(mut self) {
        self.terminate_inner();
    }

    fn terminate_inner(&mut self) {
        self.stdin.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn finish(mut self) -> Result<(), String> {
        let flush_res = self
            .stdin
            .take()
            .map(|mut s| s.flush())
            .transpose();
        let Some(mut child) = self.child.take() else {
            return Ok(());
        };
        let status = child
            .wait()
            .map_err(|err| format!("等待 FFmpeg 退出失败 ({}): {err}", self.encoder_name))?;
        if let Err(err) = flush_res {
            return Err(format!("刷新 FFmpeg stdin 失败 ({}): {err}", self.encoder_name));
        }
        if status.success() {
            Ok(())
        } else {
            Err(format!(
                "FFmpeg 实时编码异常退出 ({}): {:?}",
                self.encoder_name,
                status.code()
            ))
        }
    }
}

impl Drop for SpawnedEncoder {
    fn drop(&mut self) {
        self.terminate_inner();
    }
}

fn spawn_encoder_process(
    ffmpeg_bin: &Path,
    width: u32,
    height: u32,
    fps: u32,
    encoder: &str,
    output_path: &Path,
) -> Result<SpawnedEncoder, String> {
    let args = build_realtime_ffmpeg_args(width, height, fps, encoder, output_path);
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
        return Err(format!("无法获取 FFmpeg stdin 句柄 ({encoder})"));
    };
    Ok(SpawnedEncoder {
        encoder_name: encoder.to_string(),
        child: Some(child),
        stdin: Some(stdin),
    })
}

pub struct RealtimeEncoderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub output_path: PathBuf,
    pub preferred_h264: String,
    pub available_h264: Vec<String>,
}

/// 时钟差值驱动 CFR 实时编码句柄，输出 `{project_dir}/raw_screen.mp4`。
pub struct RealtimeEncoderHandle {
    stop_flag: Arc<AtomicBool>,
    final_duration_ns: Arc<AtomicU64>,
    thread: Option<JoinHandle<Result<u64, String>>>,
}

impl RealtimeEncoderHandle {
    pub fn start(
        config: RealtimeEncoderConfig,
        frame_rx: Receiver<CapturedFrame>,
        recycle_tx: Sender<Vec<u8>>,
        clock: Arc<RecordingClock>,
    ) -> Result<Self, AppError> {
        let ffmpeg_bin = resolve_media_binary("ffmpeg")?;
        let fallback_chain =
            build_encoder_fallback_chain(&config.preferred_h264, &config.available_h264);

        let mut initial_encoder = None;
        let mut start_index = 0usize;
        let mut last_err = None;
        for (idx, candidate) in fallback_chain.iter().enumerate() {
            match spawn_encoder_process(
                &ffmpeg_bin,
                config.width,
                config.height,
                config.fps,
                candidate,
                &config.output_path,
            ) {
                Ok(proc) => {
                    initial_encoder = Some(proc);
                    start_index = idx;
                    break;
                }
                Err(err) => last_err = Some(err),
            }
        }
        let Some(active_encoder) = initial_encoder else {
            return Err(AppError {
                code: AppErrorCode::EncoderInitFailed,
                message: "无法启动任何可用的 H.264 实时编码器".into(),
                detail: last_err,
            });
        };

        let stop_flag = Arc::new(AtomicBool::new(false));
        let final_duration_ns = Arc::new(AtomicU64::new(0));
        let stop_for_thread = stop_flag.clone();
        let final_for_thread = final_duration_ns.clone();

        let builder = thread::Builder::new().name("xstudio-realtime-enc".into());
        let active_holder = std::sync::Arc::new(parking_lot::Mutex::new(Some(active_encoder)));
        let active_for_thread = active_holder.clone();
        let thread = match builder.spawn(move || {
            let Some(encoder) = active_for_thread.lock().take() else {
                return Err("编码器实例不可用".into());
            };
            run_cfr_feed_loop(
                ffmpeg_bin,
                config,
                fallback_chain,
                start_index,
                encoder,
                frame_rx,
                recycle_tx,
                clock,
                stop_for_thread,
                final_for_thread,
            )
        }) {
            Ok(t) => t,
            Err(err) => {
                if let Some(encoder) = active_holder.lock().take() {
                    encoder.kill_and_wait();
                }
                return Err(AppError {
                    code: AppErrorCode::EncoderInitFailed,
                    message: "无法启动实时编码馈送线程".into(),
                    detail: Some(err.to_string()),
                });
            }
        };

        Ok(Self {
            stop_flag,
            final_duration_ns,
            thread: Some(thread),
        })
    }

    pub fn stop(&mut self, final_duration_ns: u64) -> Result<u64, AppError> {
        self.final_duration_ns
            .store(final_duration_ns, Ordering::Release);
        self.stop_flag.store(true, Ordering::Release);
        let Some(handle) = self.thread.take() else {
            return Ok(0);
        };
        match handle.join() {
            Ok(Ok(frames)) => Ok(frames),
            Ok(Err(err)) => Err(AppError {
                code: AppErrorCode::EncoderInitFailed,
                message: "实时视频编码收尾失败".into(),
                detail: Some(err),
            }),
            Err(_) => Err(AppError {
                code: AppErrorCode::EncoderInitFailed,
                message: "实时视频编码线程异常中止".into(),
                detail: None,
            }),
        }
    }
}

impl Drop for RealtimeEncoderHandle {
    fn drop(&mut self) {
        if self.thread.is_some() {
            let _ = self.stop(self.final_duration_ns.load(Ordering::Acquire));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_cfr_feed_loop(
    ffmpeg_bin: PathBuf,
    config: RealtimeEncoderConfig,
    fallback_chain: Vec<String>,
    mut encoder_idx: usize,
    active_encoder: SpawnedEncoder,
    frame_rx: Receiver<CapturedFrame>,
    recycle_tx: Sender<Vec<u8>>,
    clock: Arc<RecordingClock>,
    stop_flag: Arc<AtomicBool>,
    final_duration_ns: Arc<AtomicU64>,
) -> Result<u64, String> {
    let mut active_encoder: Option<SpawnedEncoder> = Some(active_encoder);
    let expected_frame_bytes = (config.width as usize)
        .saturating_mul(config.height as usize)
        .saturating_mul(4);
    let mut last_frame_buf: Vec<u8> = Vec::new();
    let mut early_cache: Vec<Vec<u8>> = Vec::with_capacity(EARLY_FALLBACK_FRAME_LIMIT as usize);
    let mut written_video_frames: u64 = 0;

    let write_one_frame = |frame_bytes: &[u8],
                           written: &mut u64,
                           cache: &mut Vec<Vec<u8>>,
                           enc_idx: &mut usize,
                           encoder_slot: &mut Option<SpawnedEncoder>|
     -> Result<(), String> {
        let write_ok = encoder_slot
            .as_mut()
            .and_then(|enc| enc.stdin.as_mut())
            .is_some_and(|stdin| stdin.write_all(frame_bytes).is_ok());

        if write_ok {
            if *written < EARLY_FALLBACK_FRAME_LIMIT {
                cache.push(frame_bytes.to_vec());
            }
            *written += 1;
            if *written >= EARLY_FALLBACK_FRAME_LIMIT && !cache.is_empty() {
                cache.clear();
                cache.shrink_to_fit();
            }
            return Ok(());
        }

        // 前 5 帧失败自动沿回退链切换编码器：先终止旧进程释放 Windows 文件锁，再启动新进程重放
        if *written < EARLY_FALLBACK_FRAME_LIMIT {
            if let Some(old) = encoder_slot.take() {
                old.kill_and_wait();
            }
            while *enc_idx + 1 < fallback_chain.len() {
                *enc_idx += 1;
                let next_name = &fallback_chain[*enc_idx];
                let mut candidate = match spawn_encoder_process(
                    &ffmpeg_bin,
                    config.width,
                    config.height,
                    config.fps,
                    next_name,
                    &config.output_path,
                ) {
                    Ok(proc) => proc,
                    Err(_) => continue,
                };

                let mut replay_ok = true;
                if let Some(stdin) = candidate.stdin.as_mut() {
                    for cached in cache.iter() {
                        if stdin.write_all(cached).is_err() {
                            replay_ok = false;
                            break;
                        }
                    }
                    if replay_ok && stdin.write_all(frame_bytes).is_err() {
                        replay_ok = false;
                    }
                } else {
                    replay_ok = false;
                }

                if replay_ok {
                    *encoder_slot = Some(candidate);
                    cache.push(frame_bytes.to_vec());
                    *written += 1;
                    if *written >= EARLY_FALLBACK_FRAME_LIMIT {
                        cache.clear();
                        cache.shrink_to_fit();
                    }
                    return Ok(());
                }
                candidate.kill_and_wait();
            }
        }
        let name = encoder_slot
            .as_ref()
            .map(|e| e.encoder_name.as_str())
            .unwrap_or("none");
        Err(format!("写入 FFmpeg 视频帧失败 ({name})"))
    };

    loop {
        // 非阻塞抽干队列，仅保留尺寸匹配的最新帧并立即归还旧槽位
        while let Ok(frame) = frame_rx.try_recv() {
            if frame.width == config.width
                && frame.height == config.height
                && frame.data.len() == expected_frame_bytes
            {
                let old = std::mem::replace(&mut last_frame_buf, frame.data);
                if old.capacity() >= expected_frame_bytes {
                    let _ = recycle_tx.try_send(old);
                }
            } else {
                let _ = recycle_tx.try_send(frame.data);
            }
        }

        let mut wrote_any = false;
        if !last_frame_buf.is_empty() {
            if let Some(pts_ns) = clock.sample_pts_ns(Instant::now()) {
                let target_frames = target_video_frames(pts_ns, config.fps);
                while written_video_frames < target_frames {
                    write_one_frame(
                        &last_frame_buf,
                        &mut written_video_frames,
                        &mut early_cache,
                        &mut encoder_idx,
                        &mut active_encoder,
                    )?;
                    wrote_any = true;
                }
            }
        }

        if stop_flag.load(Ordering::Acquire) {
            break;
        }

        if !wrote_any {
            thread::sleep(FEED_IDLE_SLEEP);
        }
    }

    // 停录收尾：按 final_duration_ns 对齐剩余帧（若有首帧则至少写入 1 帧）
    let final_ns = final_duration_ns.load(Ordering::Acquire);
    if !last_frame_buf.is_empty() {
        let target_frames = target_video_frames(final_ns, config.fps).max(1);
        while written_video_frames < target_frames {
            write_one_frame(
                &last_frame_buf,
                &mut written_video_frames,
                &mut early_cache,
                &mut encoder_idx,
                &mut active_encoder,
            )?;
        }
        let _ = recycle_tx.try_send(last_frame_buf);
    }

    if written_video_frames == 0 {
        if let Some(enc) = active_encoder.take() {
            enc.kill_and_wait();
        }
        let _ = std::fs::remove_file(&config.output_path);
        return Ok(0);
    }

    if let Some(enc) = active_encoder.take() {
        enc.finish()?;
    }
    Ok(written_video_frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_video_frames_matches_cfr_formula() {
        assert_eq!(target_video_frames(0, 60), 0);
        assert_eq!(target_video_frames(16_666_666, 60), 0);
        assert_eq!(target_video_frames(16_666_667, 60), 1);
        assert_eq!(target_video_frames(500_000_000, 60), 30);
        assert_eq!(target_video_frames(1_000_000_000, 60), 60);
        assert_eq!(target_video_frames(1_000_000_000, 30), 30);
    }

    #[test]
    fn fallback_chain_deduplicates_and_ends_with_libx264() {
        let chain = build_encoder_fallback_chain(
            "h264_nvenc",
            &["h264_nvenc".into(), "h264_qsv".into()],
        );
        assert_eq!(chain, vec!["h264_nvenc", "h264_qsv", "libx264"]);

        let sw_only = build_encoder_fallback_chain("", &[]);
        assert_eq!(sw_only, vec!["libx264"]);
    }

    #[test]
    fn realtime_libx264_args_match_spec() {
        assert_eq!(
            realtime_encoder_args("libx264"),
            &["-preset", "ultrafast", "-crf", "18", "-g", "30"]
        );
    }
}

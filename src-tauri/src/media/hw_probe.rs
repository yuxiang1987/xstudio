use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::commands::error::{AppError, AppErrorCode};
use crate::commands::export_cmd::HardwareEncoderReport;
use crate::media::ffmpeg_cmd::{resolve_media_binary, spawn_media_command};

pub const PROBE_TIMEOUT_MS: u64 = 1500;
pub const H264_CANDIDATES: [&str; 5] = [
    "h264_nvenc",
    "h264_qsv",
    "h264_amf",
    "h264_mf",
    "libx264",
];
pub const HEVC_CANDIDATES: [&str; 5] = [
    "hevc_nvenc",
    "hevc_qsv",
    "hevc_amf",
    "hevc_mf",
    "libx265",
];

const PROBE_POLL_INTERVAL_MS: u64 = 10;

/// 构造 `256x256` 单帧硬件编码实测参数（避开 NVENC 约 `146x146` 最小分辨率下限）。
/// 对应 `docs/TDD.md:884` 的基础参数；对 MediaFoundation 编码器额外要求 `-hw_encoding true` 与 `nv12`。
pub fn build_probe_args(candidate: &str) -> Vec<&str> {
    let mut args = vec![
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=256x256:r=30:d=0.04",
        "-frames:v",
        "1",
        "-c:v",
        candidate,
    ];
    if matches!(candidate, "h264_mf" | "hevc_mf") {
        args.extend(["-hw_encoding", "true", "-pix_fmt", "nv12"]);
    } else {
        args.extend(["-pix_fmt", "yuv420p"]);
    }
    args.extend(["-f", "null", "-"]);
    args
}

/// 返回 `docs/TDD.md:888-898` 定义的导出期标准编码器参数。
/// 所有 HEVC 编码器均携带 `-tag:v hvc1`；通用容器参数 `-pix_fmt yuv420p -movflags +faststart`
/// 由导出管线统一附加。
#[allow(dead_code)] // 供后续 P1-T2 / P3-T4 录制与导出管线调用
pub fn encoder_export_args(encoder: &str) -> &'static [&'static str] {
    match encoder {
        "h264_nvenc" => &[
            "-preset",
            "p2",
            "-rc",
            "vbr",
            "-cq",
            "20",
            "-b:v",
            "0",
            "-profile:v",
            "high",
        ],
        "h264_qsv" => &[
            "-preset",
            "medium",
            "-global_quality",
            "20",
            "-look_ahead",
            "0",
            "-profile:v",
            "high",
        ],
        "h264_amf" => &[
            "-quality",
            "quality",
            "-rc",
            "cqp",
            "-qp_i",
            "20",
            "-qp_p",
            "20",
            "-profile:v",
            "high",
        ],
        "h264_mf" => &[
            "-rate_control",
            "quality",
            "-quality",
            "85",
            "-hw_encoding",
            "true",
        ],
        "libx264" => &["-preset", "veryfast", "-crf", "20", "-profile:v", "high"],
        "hevc_nvenc" => &[
            "-preset",
            "p2",
            "-rc",
            "vbr",
            "-cq",
            "22",
            "-b:v",
            "0",
            "-tag:v",
            "hvc1",
        ],
        "hevc_qsv" => &[
            "-preset",
            "medium",
            "-global_quality",
            "22",
            "-tag:v",
            "hvc1",
        ],
        "hevc_amf" => &[
            "-quality",
            "quality",
            "-rc",
            "cqp",
            "-qp_i",
            "22",
            "-qp_p",
            "22",
            "-tag:v",
            "hvc1",
        ],
        "hevc_mf" => &[
            "-rate_control",
            "quality",
            "-quality",
            "85",
            "-hw_encoding",
            "true",
            "-tag:v",
            "hvc1",
        ],
        "libx265" => &["-preset", "fast", "-crf", "22", "-tag:v", "hvc1"],
        _ => &[],
    }
}

fn probe_single_encoder(ffmpeg_bin: &Path, candidate: &str) -> bool {
    let args = build_probe_args(candidate);
    let Ok(mut child) =
        spawn_media_command(ffmpeg_bin, &args, Stdio::null(), Stdio::null(), Stdio::null())
    else {
        return false;
    };

    let deadline = Instant::now() + Duration::from_millis(PROBE_TIMEOUT_MS);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                thread::sleep(Duration::from_millis(PROBE_POLL_INTERVAL_MS));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// 按 `docs/PRD.md:284-285` 优先级依次执行 `256x256` 单帧编码探测。
/// 若 H.264 候选全部不可用，返回 `AppErrorCode::EncoderInitFailed`；
/// 若仅 HEVC 候选全部不可用，`preferred_hevc` 返回空字符串，避免阻塞 H.264 导出。
pub fn probe_all_encoders() -> Result<HardwareEncoderReport, AppError> {
    let ffmpeg_bin = resolve_media_binary("ffmpeg")?;

    let h264: Vec<String> = H264_CANDIDATES
        .iter()
        .filter(|candidate| probe_single_encoder(&ffmpeg_bin, candidate))
        .map(|candidate| (*candidate).to_string())
        .collect();

    let hevc: Vec<String> = HEVC_CANDIDATES
        .iter()
        .filter(|candidate| probe_single_encoder(&ffmpeg_bin, candidate))
        .map(|candidate| (*candidate).to_string())
        .collect();

    let Some(preferred_h264) = h264.first().cloned() else {
        return Err(AppError {
            code: AppErrorCode::EncoderInitFailed,
            message: "未检测到任何可用的 H.264 视频编码器".to_string(),
            detail: None,
        });
    };

    // 仅缺少 HEVC 编码器时不阻塞默认 H.264 导出，preferred_hevc 保持为空字符串。
    let preferred_hevc = hevc.first().cloned().unwrap_or_default();

    Ok(HardwareEncoderReport {
        h264,
        hevc,
        preferred_h264,
        preferred_hevc,
    })
}

/// 硬件编码器探测结果的轻量内存缓存，由 Tauri `app.manage` 托管。
#[derive(Default, Clone)]
pub struct EncoderProbeCache(Arc<Mutex<Option<HardwareEncoderReport>>>);

impl EncoderProbeCache {
    pub fn get_or_probe(&self, force_refresh: bool) -> Result<HardwareEncoderReport, AppError> {
        if !force_refresh {
            let guard = self.0.lock().unwrap_or_else(|err| err.into_inner());
            if let Some(report) = guard.as_ref() {
                return Ok(report.clone());
            }
        }

        // 探测子进程耗时较长，释放锁后再执行探测，避免长时间阻塞并发读取。
        let report = probe_all_encoders()?;
        let mut guard = self.0.lock().unwrap_or_else(|err| err.into_inner());
        *guard = Some(report.clone());
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_timeout_matches_spec() {
        assert_eq!(PROBE_TIMEOUT_MS, 1500);
    }

    #[test]
    fn build_probe_args_matches_256x256_spec() {
        let args = build_probe_args("h264_nvenc");
        assert_eq!(
            args,
            [
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=256x256:r=30:d=0.04",
                "-frames:v",
                "1",
                "-c:v",
                "h264_nvenc",
                "-pix_fmt",
                "yuv420p",
                "-f",
                "null",
                "-",
            ]
        );
    }

    #[test]
    fn candidate_order_matches_prd() {
        assert_eq!(
            H264_CANDIDATES,
            ["h264_nvenc", "h264_qsv", "h264_amf", "h264_mf", "libx264"]
        );
        assert_eq!(
            HEVC_CANDIDATES,
            ["hevc_nvenc", "hevc_qsv", "hevc_amf", "hevc_mf", "libx265"]
        );
    }

    #[test]
    fn hevc_encoder_export_args_include_hvc1_tag() {
        for encoder in HEVC_CANDIDATES {
            let args = encoder_export_args(encoder);
            assert!(
                args.windows(2).any(|pair| pair == ["-tag:v", "hvc1"]),
                "HEVC encoder {encoder} must include -tag:v hvc1"
            );
        }

        for encoder in H264_CANDIDATES {
            assert!(
                !encoder_export_args(encoder).is_empty(),
                "H.264 encoder {encoder} must define export args"
            );
        }
    }
}

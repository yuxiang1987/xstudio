use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::commands::error::{AppError, AppErrorCode};
use crate::commands::project_cmd::SavedFileResponse;
use crate::input::hotkeys::HotkeyRegistryState;
use crate::media::export_pipeline::ExportManager;
use crate::media::hw_probe::EncoderProbeCache;
use crate::project::schema::{
    AppearanceConfig, AudioMixConfig, CursorConfig, ExportFormat, TimelineClip, ZoomClip,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HardwareEncoderReport {
    pub h264: Vec<String>,
    pub hevc: Vec<String>,
    pub preferred_h264: String,
    pub preferred_hevc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StartExportRequest {
    pub project_file_path: String,
    pub output_path: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub format: ExportFormat,
    pub total_frames: u64,
    pub clips: Vec<TimelineClip>,
    pub audio_mix: AudioMixConfig,
    #[serde(default)]
    pub appearance: Option<AppearanceConfig>,
    #[serde(default)]
    pub cursor: Option<CursorConfig>,
    #[serde(default)]
    pub zooms: Option<Vec<ZoomClip>>,
    #[serde(default)]
    pub use_native_gpu: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StartExportResponse {
    pub export_id: String,
    pub frame_stream_port: u16,
    pub auth_token: String,
    pub selected_encoder: String,
    pub decode_width: u32,
    pub decode_height: u32,
}

#[tauri::command]
pub async fn probe_hardware_encoders(
    force_refresh: Option<bool>,
    cache: tauri::State<'_, EncoderProbeCache>,
) -> Result<HardwareEncoderReport, AppError> {
    let cache = cache.inner().clone();
    let refresh = force_refresh.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || cache.get_or_probe(refresh))
        .await
        .map_err(|err| AppError {
            code: AppErrorCode::EncoderInitFailed,
            message: "硬件编码器探测任务执行中断".to_string(),
            detail: Some(err.to_string()),
        })?
}

#[tauri::command]
pub fn start_export_session(
    app: AppHandle,
    manager: State<'_, ExportManager>,
    probe_cache: State<'_, EncoderProbeCache>,
    hotkeys: State<'_, HotkeyRegistryState>,
    request: StartExportRequest,
) -> Result<StartExportResponse, AppError> {
    let res = manager.start_session(app, probe_cache.inner(), request)?;
    hotkeys.mark_export_started(res.export_id.clone());
    Ok(res)
}

#[tauri::command]
pub async fn finish_export_session(
    manager: State<'_, ExportManager>,
    hotkeys: State<'_, HotkeyRegistryState>,
    export_id: String,
) -> Result<SavedFileResponse, AppError> {
    let manager = manager.inner().clone();
    let id_for_task = export_id.clone();
    let res = tauri::async_runtime::spawn_blocking(move || manager.finish_session(&id_for_task)).await;
    hotkeys.mark_export_ended(&export_id);
    res.map_err(|err| AppError {
        code: AppErrorCode::EncoderInitFailed,
        message: "导出封装任务执行中断".into(),
        detail: Some(err.to_string()),
    })?
}

#[tauri::command]
pub async fn cancel_export_session(
    manager: State<'_, ExportManager>,
    hotkeys: State<'_, HotkeyRegistryState>,
    export_id: String,
) -> Result<(), AppError> {
    let manager = manager.inner().clone();
    let id_for_task = export_id.clone();
    let res = tauri::async_runtime::spawn_blocking(move || manager.cancel_session(&id_for_task)).await;
    hotkeys.mark_export_ended(&export_id);
    res.map_err(|err| AppError {
        code: AppErrorCode::EncoderInitFailed,
        message: "取消导出任务执行中断".into(),
        detail: Some(err.to_string()),
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serializes_hardware_encoder_report_keys() {
        let report = HardwareEncoderReport {
            h264: vec!["h264_nvenc".into(), "libx264".into()],
            hevc: vec!["hevc_nvenc".into()],
            preferred_h264: "h264_nvenc".into(),
            preferred_hevc: "hevc_nvenc".into(),
        };
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            json!({
                "h264": ["h264_nvenc", "libx264"],
                "hevc": ["hevc_nvenc"],
                "preferredH264": "h264_nvenc",
                "preferredHevc": "hevc_nvenc"
            })
        );
    }
}

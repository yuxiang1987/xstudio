use std::path::Path;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::audio::{self, wav_writer, MicPreviewManager};
use crate::commands::error::AppError;
use crate::project::storage;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceInfo {
    pub device_id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevicesResponse {
    pub mics: Vec<AudioDeviceInfo>,
    pub has_default_loopback: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WaveformPeaksResponse {
    pub peaks: Vec<f32>,
}

#[tauri::command]
pub fn list_audio_devices() -> Result<AudioDevicesResponse, AppError> {
    audio::list_audio_devices()
}

#[tauri::command]
pub fn set_mic_preview(
    app: AppHandle,
    preview: State<'_, MicPreviewManager>,
    enabled: bool,
    device_id: Option<String>,
) -> Result<(), AppError> {
    preview.set_enabled(app, enabled, device_id)
}

#[tauri::command]
pub fn load_waveform_peaks(
    project_file_path: String,
    bucket_count: u32,
) -> Result<WaveformPeaksResponse, AppError> {
    let project_dir = storage::resolve_project_dir(Path::new(&project_file_path))?;
    let peaks = wav_writer::load_or_generate_waveform_peaks(&project_dir, bucket_count)?;
    Ok(WaveformPeaksResponse { peaks })
}

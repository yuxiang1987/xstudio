use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::commands::error::{AppError, AppErrorCode};
use crate::media::export_pipeline::save_raw_recording_to_mp4;
use crate::project::schema::{PointerTrackFile, ProjectSchema};
use crate::project::storage;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SavedFileResponse {
    pub output_path: String,
    pub file_size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAssetUrls {
    pub video_url: String,
    pub system_audio_url: Option<String>,
    pub mic_audio_url: Option<String>,
    pub waveform_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoadProjectResponse {
    pub project: ProjectSchema,
    pub asset_urls: ProjectAssetUrls,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SaveProjectResponse {
    pub updated_at: String,
}

#[tauri::command]
pub async fn save_raw_recording(
    project_file_path: String,
    target_mp4_path: String,
) -> Result<SavedFileResponse, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        save_raw_recording_to_mp4(Path::new(&project_file_path), &PathBuf::from(target_mp4_path))
    })
    .await
    .map_err(|err| AppError {
        code: AppErrorCode::EncoderInitFailed,
        message: "原片保存任务执行中断".into(),
        detail: Some(err.to_string()),
    })?
}

#[tauri::command]
pub fn load_project(
    app: AppHandle,
    project_file_path: String,
) -> Result<LoadProjectResponse, AppError> {
    let (project_dir, project, asset_urls) =
        storage::load_project_from_disk(Path::new(&project_file_path))?;
    app.asset_protocol_scope()
        .allow_directory(&project_dir, false)
        .map_err(|err| AppError {
            code: AppErrorCode::ProjectIoError,
            message: "授权工程目录 asset 协议访问失败".into(),
            detail: Some(format!("{}: {err}", project_dir.display())),
        })?;
    Ok(LoadProjectResponse {
        project,
        asset_urls,
    })
}

#[tauri::command]
pub fn load_pointer_track(project_file_path: String) -> Result<PointerTrackFile, AppError> {
    storage::load_pointer_track_from_disk(Path::new(&project_file_path))
}

#[tauri::command]
pub fn save_project(
    project_file_path: String,
    project: ProjectSchema,
) -> Result<SaveProjectResponse, AppError> {
    let updated_at = storage::save_project_atomic(Path::new(&project_file_path), &project)?;
    Ok(SaveProjectResponse { updated_at })
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AppErrorCode {
    CaptureSourceNotFound,
    CaptureTargetClosed,
    WgcInitFailed,
    InvalidRegionBounds,
    InsufficientDiskSpace,
    AudioDeviceUnavailable,
    MouseHookInstallFailed,
    HotkeyConflict,
    FfmpegNotFound,
    EncoderInitFailed,
    OutputFileLocked,
    ExportCancelled,
    ProjectIoError,
    SchemaVersionMismatch,
    InvalidStateTransition,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    pub code: AppErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl AppError {
    #[allow(dead_code)]
    pub fn not_implemented(command: &str) -> Self {
        Self {
            code: AppErrorCode::InvalidStateTransition,
            message: format!("命令 {command} 尚未实现"),
            detail: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn serializes_all_15_error_codes_as_screaming_snake_case() {
        let cases = [
            (AppErrorCode::CaptureSourceNotFound, "CAPTURE_SOURCE_NOT_FOUND"),
            (AppErrorCode::CaptureTargetClosed, "CAPTURE_TARGET_CLOSED"),
            (AppErrorCode::WgcInitFailed, "WGC_INIT_FAILED"),
            (AppErrorCode::InvalidRegionBounds, "INVALID_REGION_BOUNDS"),
            (AppErrorCode::InsufficientDiskSpace, "INSUFFICIENT_DISK_SPACE"),
            (AppErrorCode::AudioDeviceUnavailable, "AUDIO_DEVICE_UNAVAILABLE"),
            (AppErrorCode::MouseHookInstallFailed, "MOUSE_HOOK_INSTALL_FAILED"),
            (AppErrorCode::HotkeyConflict, "HOTKEY_CONFLICT"),
            (AppErrorCode::FfmpegNotFound, "FFMPEG_NOT_FOUND"),
            (AppErrorCode::EncoderInitFailed, "ENCODER_INIT_FAILED"),
            (AppErrorCode::OutputFileLocked, "OUTPUT_FILE_LOCKED"),
            (AppErrorCode::ExportCancelled, "EXPORT_CANCELLED"),
            (AppErrorCode::ProjectIoError, "PROJECT_IO_ERROR"),
            (AppErrorCode::SchemaVersionMismatch, "SCHEMA_VERSION_MISMATCH"),
            (AppErrorCode::InvalidStateTransition, "INVALID_STATE_TRANSITION"),
        ];
        assert_eq!(cases.len(), 15);
        for (code, expected) in cases {
            assert_eq!(serde_json::to_value(code).unwrap(), json!(expected));
        }
    }

    #[test]
    fn serializes_app_error_omitting_none_detail() {
        let err = AppError::not_implemented("list_capture_sources");
        let val: Value = serde_json::to_value(&err).unwrap();
        assert_eq!(val["code"], "INVALID_STATE_TRANSITION");
        assert!(val.get("detail").is_none());

        let with_detail = AppError {
            code: AppErrorCode::OutputFileLocked,
            message: "输出文件被占用".into(),
            detail: Some("C:\\out.mp4".into()),
        };
        let val_detail: Value = serde_json::to_value(&with_detail).unwrap();
        assert_eq!(val_detail["code"], "OUTPUT_FILE_LOCKED");
        assert_eq!(val_detail["detail"], "C:\\out.mp4");
    }
}

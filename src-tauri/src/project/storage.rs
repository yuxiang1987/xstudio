use std::fs::File;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::commands::error::{AppError, AppErrorCode};
use crate::commands::project_cmd::ProjectAssetUrls;
use crate::project::schema::{
    AppearanceConfig, AspectRatioPreset, AudioMixConfig, BackgroundPresetId, CursorClickEffect,
    CursorConfig, CursorRenderStyle, ExportConfig, ExportFormat, ExportResolution, FrameStyle,
    Marker, PointerTrackFile, ProjectSchema, SourceMediaInfo, TimelineClip,
};

pub const CURRENT_SCHEMA_VERSION: u32 = 1;
pub const PROJECT_FILE_NAME: &str = "project.xsc";
pub const RAW_VIDEO_NAME: &str = "raw_screen.mp4";
pub const SYS_AUDIO_NAME: &str = "audio_sys.wav";
pub const MIC_AUDIO_NAME: &str = "audio_mic.wav";
pub const POINTER_FILE_NAME: &str = "pointer.json";
pub const WAVEFORM_FILE_NAME: &str = "waveform_peaks.json";

fn io_error(message: impl Into<String>, path: &Path, err: impl std::fmt::Display) -> AppError {
    AppError {
        code: AppErrorCode::ProjectIoError,
        message: message.into(),
        detail: Some(format!("{}: {err}", path.display())),
    }
}

/// Howard Hinnant `civil_from_days`：将自 1970-01-01 起的天数转换为 UTC `(year, month, day)`。
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

fn utc_components_now() -> (i64, u32, u32, u32, u32, u32) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hour = (sod / 3_600) as u32;
    let minute = ((sod % 3_600) / 60) as u32;
    let second = (sod % 60) as u32;
    let (year, month, day) = civil_from_days(days);
    (year, month, day, hour, minute, second)
}

pub fn format_utc_iso8601_now() -> String {
    let (y, m, d, hh, mm, ss) = utc_components_now();
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

pub fn format_compact_timestamp_now() -> String {
    let (y, m, d, hh, mm, ss) = utc_components_now();
    format!("{y:04}{m:02}{d:02}_{hh:02}{mm:02}{ss:02}")
}

/// 返回默认工程根目录：`%USERPROFILE%\Videos\XStudio Projects`。
pub fn default_projects_root() -> PathBuf {
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        return PathBuf::from(profile)
            .join("Videos")
            .join("XStudio Projects");
    }
    std::env::temp_dir().join("XStudio Projects")
}

/// 在 `root` 下创建唯一的 `<YYYYMMDD_HHmmss>.xstudio` 工程目录。
pub fn create_recording_project_dir(root: &Path) -> Result<PathBuf, AppError> {
    std::fs::create_dir_all(root).map_err(|err| io_error("创建工程根目录失败", root, err))?;
    let stamp = format_compact_timestamp_now();
    for suffix in 0..10_000u32 {
        let name = if suffix == 0 {
            format!("{stamp}.xstudio")
        } else {
            format!("{stamp}_{suffix}.xstudio")
        };
        let candidate = root.join(name);
        if !candidate.exists() {
            std::fs::create_dir(&candidate)
                .map_err(|err| io_error("创建录制工程目录失败", &candidate, err))?;
            return Ok(candidate);
        }
    }
    Err(AppError {
        code: AppErrorCode::ProjectIoError,
        message: "无法生成唯一的录制工程目录名".into(),
        detail: Some(root.display().to_string()),
    })
}

/// 原子写盘：先写入同目录 `{filename}.tmp` 并调用 `File::sync_all()`，关闭句柄后再 `rename` 覆盖目标文件。
pub fn atomic_write_bytes(target_path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    let parent = target_path.parent().ok_or_else(|| AppError {
        code: AppErrorCode::ProjectIoError,
        message: "目标文件路径缺少父目录".into(),
        detail: Some(target_path.display().to_string()),
    })?;
    if !parent.exists() {
        std::fs::create_dir_all(parent)
            .map_err(|err| io_error("创建目标父目录失败", parent, err))?;
    }
    let file_name = target_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| AppError {
            code: AppErrorCode::ProjectIoError,
            message: "目标文件名无效".into(),
            detail: Some(target_path.display().to_string()),
        })?;
    let tmp_path = parent.join(format!("{file_name}.tmp"));

    {
        let mut file =
            File::create(&tmp_path).map_err(|err| io_error("创建临时文件失败", &tmp_path, err))?;
        file.write_all(bytes)
            .map_err(|err| io_error("写入临时文件失败", &tmp_path, err))?;
        file.sync_all()
            .map_err(|err| io_error("刷新临时文件到磁盘失败", &tmp_path, err))?;
    }

    if let Err(err) = std::fs::rename(&tmp_path, target_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(io_error("原子替换目标文件失败", target_path, err));
    }
    Ok(())
}

fn is_stale_temp_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".xsc.tmp") || lower.ends_with(".part.mp4") || lower.ends_with(".part.m4a")
}

/// 清理指定目录顶层遗留的 `*.xsc.tmp`、`*.part.mp4` 与 `*.part.m4a` 临时文件，返回删除数量。
pub fn cleanup_stale_temp_files(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if is_stale_temp_file_name(&name) && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// 应用启动时扫描默认工程根目录及一级 `*.xstudio` 目录，清理残余临时文件。
pub fn cleanup_projects_root_temp_files(root: &Path) -> usize {
    let mut removed = cleanup_stale_temp_files(root);
    let Ok(entries) = std::fs::read_dir(root) else {
        return removed;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let is_xstudio = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("xstudio"));
            if is_xstudio {
                removed += cleanup_stale_temp_files(&path);
            }
        }
    }
    removed
}

pub fn resolve_project_dir(project_file_path: &Path) -> Result<PathBuf, AppError> {
    if project_file_path.is_dir() {
        return Ok(project_file_path.to_path_buf());
    }
    project_file_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .ok_or_else(|| AppError {
            code: AppErrorCode::ProjectIoError,
            message: "无法解析工程文件所在目录".into(),
            detail: Some(project_file_path.display().to_string()),
        })
}

fn safe_join_media_path(project_dir: &Path, relative_name: &str) -> Result<PathBuf, AppError> {
    let rel = Path::new(relative_name);
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => {}
            _ => {
                return Err(AppError {
                    code: AppErrorCode::ProjectIoError,
                    message: "工程清单包含非法媒体相对路径".into(),
                    detail: Some(relative_name.to_string()),
                });
            }
        }
    }
    Ok(project_dir.join(rel))
}

fn percent_encode_path(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len() + 16);
    for byte in input.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    out
}

/// 将绝对本地路径转换为 `asset://localhost/...` 协议 URL（对齐 `docs/TDD.md:72,720`）。
pub fn format_asset_url(abs_path: &Path) -> String {
    let raw = abs_path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let normalized = stripped.replace('\\', "/");
    format!("asset://localhost/{}", percent_encode_path(&normalized))
}

pub fn load_project_from_disk(
    project_file_path: &Path,
) -> Result<(PathBuf, ProjectSchema, ProjectAssetUrls), AppError> {
    let canonical_file = std::fs::canonicalize(project_file_path)
        .map_err(|err| io_error("工程文件不存在或无法访问", project_file_path, err))?;
    let project_dir = resolve_project_dir(&canonical_file)?;

    // 载入期自动清理残余临时文件
    let _ = cleanup_stale_temp_files(&project_dir);

    let raw = std::fs::read_to_string(&canonical_file)
        .map_err(|err| io_error("读取 project.xsc 失败", &canonical_file, err))?;
    let project: ProjectSchema = serde_json::from_str(&raw).map_err(|err| AppError {
        code: AppErrorCode::ProjectIoError,
        message: "解析 project.xsc JSON 失败".into(),
        detail: Some(err.to_string()),
    })?;

    if project.schema_version != CURRENT_SCHEMA_VERSION {
        return Err(AppError {
            code: AppErrorCode::SchemaVersionMismatch,
            message: format!(
                "不支持的工程文件版本 {}（当前支持版本 {}）",
                project.schema_version, CURRENT_SCHEMA_VERSION
            ),
            detail: Some(canonical_file.display().to_string()),
        });
    }

    let video_path = safe_join_media_path(&project_dir, &project.source_media.video_file)?;
    let system_audio_url = match &project.source_media.system_audio_file {
        Some(name) if project.source_media.has_system_audio => {
            let p = safe_join_media_path(&project_dir, name)?;
            p.is_file().then(|| format_asset_url(&p))
        }
        _ => None,
    };
    let mic_audio_url = match &project.source_media.mic_audio_file {
        Some(name) if project.source_media.has_mic_audio => {
            let p = safe_join_media_path(&project_dir, name)?;
            p.is_file().then(|| format_asset_url(&p))
        }
        _ => None,
    };
    let waveform_url = match &project.source_media.waveform_file {
        Some(name) => {
            let p = safe_join_media_path(&project_dir, name)?;
            p.is_file().then(|| format_asset_url(&p))
        }
        None => {
            let default_wf = project_dir.join(WAVEFORM_FILE_NAME);
            default_wf.is_file().then(|| format_asset_url(&default_wf))
        }
    };

    let asset_urls = ProjectAssetUrls {
        video_url: format_asset_url(&video_path),
        system_audio_url,
        mic_audio_url,
        waveform_url,
    };

    Ok((project_dir, project, asset_urls))
}

pub fn save_project_atomic(
    project_file_path: &Path,
    project: &ProjectSchema,
) -> Result<String, AppError> {
    if project.schema_version != CURRENT_SCHEMA_VERSION {
        return Err(AppError {
            code: AppErrorCode::SchemaVersionMismatch,
            message: format!(
                "不支持保存工程文件版本 {}（当前支持版本 {}）",
                project.schema_version, CURRENT_SCHEMA_VERSION
            ),
            detail: None,
        });
    }
    let mut updated = project.clone();
    let updated_at = format_utc_iso8601_now();
    updated.updated_at = updated_at.clone();

    let bytes = serde_json::to_vec_pretty(&updated).map_err(|err| AppError {
        code: AppErrorCode::ProjectIoError,
        message: "序列化 project.xsc 失败".into(),
        detail: Some(err.to_string()),
    })?;
    atomic_write_bytes(project_file_path, &bytes)?;
    Ok(updated_at)
}

pub fn save_pointer_track_atomic(
    project_dir: &Path,
    track: &PointerTrackFile,
) -> Result<(), AppError> {
    let path = project_dir.join(POINTER_FILE_NAME);
    let bytes = serde_json::to_vec(track).map_err(|err| AppError {
        code: AppErrorCode::ProjectIoError,
        message: "序列化 pointer.json 失败".into(),
        detail: Some(err.to_string()),
    })?;
    atomic_write_bytes(&path, &bytes)
}

pub fn load_pointer_track_from_disk(project_file_path: &Path) -> Result<PointerTrackFile, AppError> {
    let canonical_file = std::fs::canonicalize(project_file_path)
        .map_err(|err| io_error("工程文件不存在或无法访问", project_file_path, err))?;
    let project_dir = resolve_project_dir(&canonical_file)?;
    let pointer_path = project_dir.join(POINTER_FILE_NAME);
    let raw = std::fs::read_to_string(&pointer_path)
        .map_err(|err| io_error("读取 pointer.json 失败", &pointer_path, err))?;
    serde_json::from_str(&raw).map_err(|err| AppError {
        code: AppErrorCode::ProjectIoError,
        message: "解析 pointer.json 失败".into(),
        detail: Some(err.to_string()),
    })
}

pub struct InitialProjectParams {
    pub project_id: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_sec: f64,
    pub has_system_audio: bool,
    pub has_mic_audio: bool,
    pub markers: Vec<Marker>,
}

pub fn build_initial_project(params: InitialProjectParams) -> ProjectSchema {
    let now = format_utc_iso8601_now();
    ProjectSchema {
        schema_version: CURRENT_SCHEMA_VERSION,
        project_id: params.project_id,
        title: params.title,
        created_at: now.clone(),
        updated_at: now,
        source_media: SourceMediaInfo {
            video_file: RAW_VIDEO_NAME.to_string(),
            system_audio_file: params
                .has_system_audio
                .then(|| SYS_AUDIO_NAME.to_string()),
            mic_audio_file: params.has_mic_audio.then(|| MIC_AUDIO_NAME.to_string()),
            pointer_file: POINTER_FILE_NAME.to_string(),
            waveform_file: None,
            width: params.width,
            height: params.height,
            fps: params.fps,
            duration_sec: params.duration_sec,
            has_system_audio: params.has_system_audio,
            has_mic_audio: params.has_mic_audio,
        },
        clips: vec![TimelineClip {
            id: "clip-1".to_string(),
            label: "录制片段 1".to_string(),
            source_start: 0.0,
            source_end: params.duration_sec,
        }],
        markers: params.markers,
        zooms: Vec::new(),
        appearance: AppearanceConfig {
            background_id: BackgroundPresetId::Ocean,
            show_background: true,
            aspect_ratio: AspectRatioPreset::Ratio16x9,
            padding: 54.0,
            corner_radius: 16.0,
            shadow_intensity: 38.0,
            border_width: 0.0,
            border_color: "#FFFFFF".to_string(),
            frame_style: FrameStyle::Win11,
            tilt_3d: false,
        },
        cursor: CursorConfig {
            style: CursorRenderStyle::System,
            scale: 1.35,
            smoothness: 0.7,
            click_ripple: true,
            click_effect: CursorClickEffect::Ring,
            auto_hide_idle: false,
        },
        audio_mix: AudioMixConfig {
            system_volume: 90.0,
            mic_volume: 100.0,
            ducking_enabled: true,
        },
        export_preset: ExportConfig {
            format: ExportFormat::Mp4H264,
            resolution: ExportResolution::Res1080p,
            fps: params.fps,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}-{nanos}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn atomic_save_load_and_cleanup_stale_temps() {
        let dir = unique_temp_dir("xstudio-storage-test");
        let project_file = dir.join(PROJECT_FILE_NAME);
        let project = build_initial_project(InitialProjectParams {
            project_id: "proj-test".into(),
            title: "Test Recording".into(),
            width: 1920,
            height: 1080,
            fps: 60,
            duration_sec: 5.5,
            has_system_audio: true,
            has_mic_audio: false,
            markers: Vec::new(),
        });

        let updated_at = save_project_atomic(&project_file, &project).unwrap();
        assert!(!updated_at.is_empty());
        assert!(!dir.join("project.xsc.tmp").exists());

        // 模拟异常遗留临时文件与真实媒体文件
        std::fs::write(dir.join("project.xsc.tmp"), b"stale").unwrap();
        std::fs::write(dir.join("export.part.mp4"), b"partial").unwrap();
        std::fs::write(dir.join("keep.txt"), b"keep").unwrap();
        std::fs::write(dir.join(RAW_VIDEO_NAME), b"video").unwrap();
        std::fs::write(dir.join(SYS_AUDIO_NAME), b"audio").unwrap();

        let (loaded_dir, loaded, urls) = load_project_from_disk(&project_file).unwrap();
        assert_eq!(loaded.project_id, "proj-test");
        assert_eq!(loaded.updated_at, updated_at);
        assert!(urls.video_url.starts_with("asset://localhost/"));
        assert!(urls.system_audio_url.is_some());
        assert!(urls.mic_audio_url.is_none());

        assert!(!loaded_dir.join("project.xsc.tmp").exists());
        assert!(!loaded_dir.join("export.part.mp4").exists());
        assert!(loaded_dir.join("keep.txt").is_file());

        // 再次保存应原子覆盖已有 project.xsc
        let mut modified = loaded.clone();
        modified.title = "Updated Title".into();
        save_project_atomic(&project_file, &modified).unwrap();
        let (_, reloaded, _) = load_project_from_disk(&project_file).unwrap();
        assert_eq!(reloaded.title, "Updated Title");
        assert!(!dir.join("project.xsc.tmp").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn schema_version_mismatch_is_rejected() {
        let dir = unique_temp_dir("xstudio-schema-ver");
        let project_file = dir.join(PROJECT_FILE_NAME);
        let mut project = build_initial_project(InitialProjectParams {
            project_id: "p1".into(),
            title: "t".into(),
            width: 1280,
            height: 720,
            fps: 30,
            duration_sec: 1.0,
            has_system_audio: false,
            has_mic_audio: false,
            markers: Vec::new(),
        });
        project.schema_version = 99;
        let err = save_project_atomic(&project_file, &project).unwrap_err();
        assert_eq!(err.code, AppErrorCode::SchemaVersionMismatch);

        std::fs::write(&project_file, serde_json::to_vec(&project).unwrap()).unwrap();
        let load_err = load_project_from_disk(&project_file).unwrap_err();
        assert_eq!(load_err.code, AppErrorCode::SchemaVersionMismatch);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_and_load_project_cleanup_stale_temps_and_preserve_media() {
        let root = unique_temp_dir("xstudio-root-cleanup-test");
        let proj_dir = root.join("20261219_130000.xstudio");
        let other_dir = root.join("other_folder");
        std::fs::create_dir_all(&proj_dir).unwrap();
        std::fs::create_dir_all(&other_dir).unwrap();

        // 根目录残余与正常文件
        std::fs::write(root.join("orphan.xsc.tmp"), b"stale").unwrap();
        std::fs::write(root.join("orphan.part.mp4"), b"stale").unwrap();
        std::fs::write(root.join("orphan.part.m4a"), b"stale").unwrap();
        std::fs::write(root.join("notes.txt"), b"keep-root").unwrap();

        // 非 .xstudio 子目录内文件不应被启动扫描越界清理
        std::fs::write(other_dir.join("keep.part.mp4"), b"keep-other").unwrap();

        // 工程目录内正常媒体与三类残余临时文件
        let project_file = proj_dir.join(PROJECT_FILE_NAME);
        let project = build_initial_project(InitialProjectParams {
            project_id: "cleanup-proj".into(),
            title: "Cleanup Test".into(),
            width: 1920,
            height: 1080,
            fps: 60,
            duration_sec: 3.0,
            has_system_audio: true,
            has_mic_audio: true,
            markers: Vec::new(),
        });
        save_project_atomic(&project_file, &project).unwrap();
        std::fs::write(proj_dir.join(RAW_VIDEO_NAME), b"video-data").unwrap();
        std::fs::write(proj_dir.join(SYS_AUDIO_NAME), b"sys-data").unwrap();
        std::fs::write(proj_dir.join(MIC_AUDIO_NAME), b"mic-data").unwrap();
        std::fs::write(proj_dir.join(POINTER_FILE_NAME), b"{}").unwrap();
        std::fs::write(proj_dir.join("project.xsc.tmp"), b"stale-xsc").unwrap();
        std::fs::write(proj_dir.join("render.part.mp4"), b"stale-mp4").unwrap();
        std::fs::write(proj_dir.join("audio.part.m4a"), b"stale-m4a").unwrap();

        let removed = cleanup_projects_root_temp_files(&root);
        assert_eq!(removed, 6);

        assert!(!root.join("orphan.xsc.tmp").exists());
        assert!(!root.join("orphan.part.mp4").exists());
        assert!(!root.join("orphan.part.m4a").exists());
        assert!(root.join("notes.txt").is_file());
        assert!(other_dir.join("keep.part.mp4").is_file());

        assert!(!proj_dir.join("project.xsc.tmp").exists());
        assert!(!proj_dir.join("render.part.mp4").exists());
        assert!(!proj_dir.join("audio.part.m4a").exists());
        assert_eq!(std::fs::read(proj_dir.join(RAW_VIDEO_NAME)).unwrap(), b"video-data");
        assert_eq!(std::fs::read(proj_dir.join(SYS_AUDIO_NAME)).unwrap(), b"sys-data");
        assert_eq!(std::fs::read(proj_dir.join(MIC_AUDIO_NAME)).unwrap(), b"mic-data");
        assert!(project_file.is_file());

        // 模拟再次产生残余并在 load_project_from_disk 载入时自动清理
        std::fs::write(proj_dir.join("project.xsc.tmp"), b"stale-2").unwrap();
        std::fs::write(proj_dir.join("export.part.mp4"), b"stale-2").unwrap();
        std::fs::write(proj_dir.join("mix.part.m4a"), b"stale-2").unwrap();

        let (_, loaded, _) = load_project_from_disk(&project_file).unwrap();
        assert_eq!(loaded.project_id, "cleanup-proj");
        assert!(!proj_dir.join("project.xsc.tmp").exists());
        assert!(!proj_dir.join("export.part.mp4").exists());
        assert!(!proj_dir.join("mix.part.m4a").exists());
        assert_eq!(std::fs::read(proj_dir.join(RAW_VIDEO_NAME)).unwrap(), b"video-data");

        let _ = std::fs::remove_dir_all(&root);
    }
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CursorKind {
    Arrow,
    Ibeam,
    Hand,
    Crosshair,
    Wait,
    Other,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PointerEventKind {
    Move,
    LeftClick,
    RightClick,
    LeftUp,
    RightUp,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum StopTrigger {
    IslandButton,
    Hotkey,
    TargetClosed,
    LowDiskSpace,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PointerEventRecord {
    pub time: f64,
    pub location: NormalizedPoint,
    pub in_bounds: bool,
    pub kind: PointerEventKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor_kind: Option<CursorKind>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PointerTrackFile {
    pub schema_version: u32,
    pub capture_width: u32,
    pub capture_height: u32,
    pub stop_trigger: StopTrigger,
    pub events: Vec<PointerEventRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SourceMediaInfo {
    pub video_file: String,
    pub system_audio_file: Option<String>,
    pub mic_audio_file: Option<String>,
    pub pointer_file: String,
    pub waveform_file: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_sec: f64,
    pub has_system_audio: bool,
    pub has_mic_audio: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TimelineClip {
    pub id: String,
    pub label: String,
    pub source_start: f64,
    pub source_end: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    pub id: String,
    pub time: f64,
    pub label: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ZoomFocusMode {
    Auto,
    Fixed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ZoomOrigin {
    Automatic,
    Manual,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ZoomEasing {
    Spring,
    Cubic,
    Linear,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ZoomClip {
    pub id: String,
    pub start_time: f64,
    pub end_time: f64,
    pub enter_duration: f64,
    pub exit_duration: f64,
    pub scale: f64,
    pub mode: ZoomFocusMode,
    pub focus: NormalizedPoint,
    pub origin: ZoomOrigin,
    pub easing: ZoomEasing,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AspectRatioPreset {
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "16:9")]
    Ratio16x9,
    #[serde(rename = "9:16")]
    Ratio9x16,
    #[serde(rename = "1:1")]
    Ratio1x1,
    #[serde(rename = "4:3")]
    Ratio4x3,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FrameStyle {
    None,
    Win11,
    Browser,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BackgroundPresetId {
    Ocean,
    Cobalt,
    Sunset,
    Forest,
    Warmpaper,
    Slate,
    Violet,
    Mint,
}

fn default_show_background() -> bool {
    true
}

fn default_border_color() -> String {
    "#FFFFFF".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceConfig {
    pub background_id: BackgroundPresetId,
    #[serde(default = "default_show_background")]
    pub show_background: bool,
    pub aspect_ratio: AspectRatioPreset,
    pub padding: f64,
    pub corner_radius: f64,
    pub shadow_intensity: f64,
    #[serde(default)]
    pub border_width: f64,
    #[serde(default = "default_border_color")]
    pub border_color: String,
    pub frame_style: FrameStyle,
    #[serde(rename = "tilt3D")]
    pub tilt_3d: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CursorRenderStyle {
    System,
    White,
    Terracotta,
    Gradient,
    Dot,
    Pencil,
    Hand,
    Neon,
    Hidden,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CursorClickEffect {
    Press,
    Ring,
    DoubleRing,
    Halo,
    Burst,
    Sparks,
}

fn default_click_effect() -> CursorClickEffect {
    CursorClickEffect::Ring
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CursorConfig {
    pub style: CursorRenderStyle,
    pub scale: f64,
    pub smoothness: f64,
    pub click_ripple: bool,
    #[serde(default = "default_click_effect")]
    pub click_effect: CursorClickEffect,
    pub auto_hide_idle: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioMixConfig {
    pub system_volume: f64,
    pub mic_volume: f64,
    pub ducking_enabled: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Mp4H264,
    Mp4Hevc,
    M4aAudio,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExportResolution {
    #[serde(rename = "1080p")]
    Res1080p,
    #[serde(rename = "2k")]
    Res2k,
    #[serde(rename = "4k")]
    Res4k,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExportConfig {
    pub format: ExportFormat,
    pub resolution: ExportResolution,
    pub fps: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSchema {
    pub schema_version: u32,
    pub project_id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub source_media: SourceMediaInfo,
    pub clips: Vec<TimelineClip>,
    pub markers: Vec<Marker>,
    pub zooms: Vec<ZoomClip>,
    pub appearance: AppearanceConfig,
    pub cursor: CursorConfig,
    pub audio_mix: AudioMixConfig,
    pub export_preset: ExportConfig,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn serializes_special_enum_literals_and_tilt3d() {
        assert_eq!(serde_json::to_value(AspectRatioPreset::Auto).unwrap(), json!("auto"));
        assert_eq!(serde_json::to_value(AspectRatioPreset::Ratio16x9).unwrap(), json!("16:9"));
        assert_eq!(serde_json::to_value(AspectRatioPreset::Ratio9x16).unwrap(), json!("9:16"));
        assert_eq!(serde_json::to_value(AspectRatioPreset::Ratio1x1).unwrap(), json!("1:1"));
        assert_eq!(serde_json::to_value(AspectRatioPreset::Ratio4x3).unwrap(), json!("4:3"));

        assert_eq!(serde_json::to_value(ExportFormat::Mp4H264).unwrap(), json!("mp4_h264"));
        assert_eq!(serde_json::to_value(ExportFormat::Mp4Hevc).unwrap(), json!("mp4_hevc"));
        assert_eq!(serde_json::to_value(ExportFormat::M4aAudio).unwrap(), json!("m4a_audio"));

        assert_eq!(serde_json::to_value(ExportResolution::Res1080p).unwrap(), json!("1080p"));
        assert_eq!(serde_json::to_value(ExportResolution::Res2k).unwrap(), json!("2k"));
        assert_eq!(serde_json::to_value(ExportResolution::Res4k).unwrap(), json!("4k"));

        assert_eq!(serde_json::to_value(FrameStyle::Win11).unwrap(), json!("win11"));
        assert_eq!(serde_json::to_value(BackgroundPresetId::Warmpaper).unwrap(), json!("warmpaper"));
        assert_eq!(serde_json::to_value(CursorKind::Ibeam).unwrap(), json!("ibeam"));
        assert_eq!(serde_json::to_value(PointerEventKind::LeftClick).unwrap(), json!("leftClick"));
        assert_eq!(serde_json::to_value(StopTrigger::LowDiskSpace).unwrap(), json!("lowDiskSpace"));
        assert_eq!(serde_json::to_value(CursorRenderStyle::System).unwrap(), json!("system"));
    }

    #[test]
    fn serializes_project_schema_and_pointer_track_roundtrip() {
        let project = ProjectSchema {
            schema_version: 1,
            project_id: "proj-1".into(),
            title: "Demo".into(),
            created_at: "2026-12-17T14:30:22Z".into(),
            updated_at: "2026-12-17T14:31:00Z".into(),
            source_media: SourceMediaInfo {
                video_file: "raw_screen.mp4".into(),
                system_audio_file: Some("audio_sys.wav".into()),
                mic_audio_file: None,
                pointer_file: "pointer.json".into(),
                waveform_file: None,
                width: 1920,
                height: 1080,
                fps: 60,
                duration_sec: 12.5,
                has_system_audio: true,
                has_mic_audio: false,
            },
            clips: vec![TimelineClip {
                id: "clip-1".into(),
                label: "Intro".into(),
                source_start: 0.0,
                source_end: 12.5,
            }],
            markers: vec![Marker {
                id: "m-1".into(),
                time: 3.2,
                label: "Key step".into(),
            }],
            zooms: vec![ZoomClip {
                id: "z-1".into(),
                start_time: 2.0,
                end_time: 4.8,
                enter_duration: 0.7,
                exit_duration: 0.7,
                scale: 1.6,
                mode: ZoomFocusMode::Auto,
                focus: NormalizedPoint { x: 0.5, y: 0.5 },
                origin: ZoomOrigin::Automatic,
                easing: ZoomEasing::Spring,
            }],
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
                fps: 60,
            },
        };

        let value: Value = serde_json::to_value(&project).unwrap();
        assert_eq!(value["schemaVersion"], 1);
        assert_eq!(value["sourceMedia"]["micAudioFile"], Value::Null);
        assert_eq!(value["appearance"]["aspectRatio"], "16:9");
        assert_eq!(value["appearance"]["tilt3D"], false);
        assert!(value["appearance"].get("tilt3d").is_none());
        assert_eq!(value["exportPreset"]["format"], "mp4_h264");
        assert_eq!(value["exportPreset"]["resolution"], "1080p");

        let roundtrip: ProjectSchema = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(roundtrip, project);

        // Legacy project.xsc without showBackground / borderWidth / borderColor must deserialize with safe defaults.
        let mut legacy_val = value;
        let legacy_app = legacy_val["appearance"].as_object_mut().unwrap();
        legacy_app.remove("showBackground");
        legacy_app.remove("borderWidth");
        legacy_app.remove("borderColor");
        let legacy_rt: ProjectSchema = serde_json::from_value(legacy_val).unwrap();
        assert!(legacy_rt.appearance.show_background);
        assert_eq!(legacy_rt.appearance.border_width, 0.0);
        assert_eq!(legacy_rt.appearance.border_color, "#FFFFFF");

        let track = PointerTrackFile {
            schema_version: 1,
            capture_width: 1920,
            capture_height: 1080,
            stop_trigger: StopTrigger::IslandButton,
            events: vec![
                PointerEventRecord {
                    time: 0.5,
                    location: NormalizedPoint { x: 0.25, y: 0.75 },
                    in_bounds: true,
                    kind: PointerEventKind::Move,
                    cursor_kind: None,
                },
                PointerEventRecord {
                    time: 1.0,
                    location: NormalizedPoint { x: 1.2, y: 0.5 },
                    in_bounds: false,
                    kind: PointerEventKind::LeftClick,
                    cursor_kind: Some(CursorKind::Hand),
                },
            ],
        };

        let track_val: Value = serde_json::to_value(&track).unwrap();
        assert_eq!(track_val["stopTrigger"], "islandButton");
        assert!(track_val["events"][0].get("cursorKind").is_none());
        assert_eq!(track_val["events"][1]["cursorKind"], "hand");
        assert_eq!(track_val["events"][1]["kind"], "leftClick");
        let track_rt: PointerTrackFile = serde_json::from_value(track_val).unwrap();
        assert_eq!(track_rt, track);
    }
}

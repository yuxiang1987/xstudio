// Pure shared data models, error codes, IPC contracts, and backend event payloads.
// Zero DOM, zero React, and zero @tauri-apps/* dependencies.

export interface NormalizedPoint {
  x: number;
  y: number;
}

export type CursorKind = 'arrow' | 'ibeam' | 'hand' | 'crosshair' | 'wait' | 'other';

export type PointerEventKind = 'move' | 'leftClick' | 'rightClick' | 'leftUp' | 'rightUp';

export type StopTrigger = 'islandButton' | 'hotkey' | 'targetClosed' | 'lowDiskSpace';

export interface PointerEventRecord {
  time: number;
  location: NormalizedPoint;
  inBounds: boolean;
  kind: PointerEventKind;
  cursorKind?: CursorKind;
}

export interface PointerTrackFile {
  schemaVersion: 1;
  captureWidth: number;
  captureHeight: number;
  stopTrigger: StopTrigger;
  events: PointerEventRecord[];
}

export interface SourceMediaInfo {
  videoFile: string;
  systemAudioFile: string | null;
  micAudioFile: string | null;
  pointerFile: string;
  waveformFile: string | null;
  width: number;
  height: number;
  fps: 30 | 60;
  durationSec: number;
  hasSystemAudio: boolean;
  hasMicAudio: boolean;
}

export interface TimelineClip {
  id: string;
  label: string;
  sourceStart: number;
  sourceEnd: number;
}

export type ZoomFocusMode = 'auto' | 'fixed';
export type ZoomOrigin = 'automatic' | 'manual';
export type ZoomEasing = 'spring' | 'cubic' | 'linear';
export type ZoomMotionType = '2d' | '3d';
export type Motion3DIntensity = 'subtle' | 'default' | 'strong';
export type Motion3DTiltPreset = 'auto' | 'left' | 'right' | 'top' | 'bottom' | 'custom';

export interface ZoomClip {
  id: string;
  startTime: number;
  endTime: number;
  enterDuration: number;
  exitDuration: number;
  scale: number;
  mode: ZoomFocusMode;
  focus: NormalizedPoint;
  origin: ZoomOrigin;
  easing: ZoomEasing;
  motionType?: ZoomMotionType;
  intensity?: Motion3DIntensity;
  tiltPreset?: Motion3DTiltPreset;
  rotateX?: number;
  rotateY?: number;
  rotateZ?: number;
  offsetX?: number;
  offsetY?: number;
}

export type AspectRatioPreset = 'auto' | '16:9' | '9:16' | '1:1' | '4:3';
export type FrameStyle = 'none' | 'win11' | 'browser';
export type BackgroundPresetId =
  | 'ocean'
  | 'cobalt'
  | 'sunset'
  | 'forest'
  | 'warmpaper'
  | 'slate'
  | 'violet'
  | 'mint';

export interface AppearanceConfig {
  backgroundId: BackgroundPresetId;
  showBackground?: boolean;
  aspectRatio: AspectRatioPreset;
  padding: number;
  cornerRadius: number;
  shadowIntensity: number;
  borderWidth?: number;
  borderColor?: string;
  frameStyle: FrameStyle;
  tilt3D: boolean;
}

export type CursorRenderStyle =
  | 'system'
  | 'white'
  | 'terracotta'
  | 'gradient'
  | 'dot'
  | 'pencil'
  | 'hand'
  | 'neon'
  | 'hidden';

export type CursorClickEffect = 'press' | 'ring' | 'doubleRing' | 'halo' | 'burst' | 'sparks';

export interface CursorConfig {
  style: CursorRenderStyle;
  scale: number;
  smoothness: number;
  clickRipple: boolean;
  clickEffect?: CursorClickEffect;
  autoHideIdle: boolean;
}

export interface AudioMixConfig {
  systemVolume: number;
  micVolume: number;
  duckingEnabled: boolean;
}

export type ExportFormat = 'mp4_h264' | 'mp4_hevc' | 'm4a_audio' | 'gif';
export type ExportResolution = '1080p' | '2k' | '4k';

export interface ExportConfig {
  format: ExportFormat;
  resolution: ExportResolution;
  fps: 30 | 60;
}

export interface ProjectSchema {
  schemaVersion: 1;
  projectId: string;
  title: string;
  createdAt: string;
  updatedAt: string;
  sourceMedia: SourceMediaInfo;
  clips: TimelineClip[];
  zooms: ZoomClip[];
  appearance: AppearanceConfig;
  cursor: CursorConfig;
  audioMix: AudioMixConfig;
  exportPreset: ExportConfig;
}

// Unified IPC error codes (15 variants, SCREAMING_SNAKE_CASE)

export type AppErrorCode =
  | 'CAPTURE_SOURCE_NOT_FOUND'
  | 'CAPTURE_TARGET_CLOSED'
  | 'WGC_INIT_FAILED'
  | 'INVALID_REGION_BOUNDS'
  | 'INSUFFICIENT_DISK_SPACE'
  | 'AUDIO_DEVICE_UNAVAILABLE'
  | 'MOUSE_HOOK_INSTALL_FAILED'
  | 'HOTKEY_CONFLICT'
  | 'FFMPEG_NOT_FOUND'
  | 'ENCODER_INIT_FAILED'
  | 'OUTPUT_FILE_LOCKED'
  | 'EXPORT_CANCELLED'
  | 'PROJECT_IO_ERROR'
  | 'SCHEMA_VERSION_MISMATCH'
  | 'INVALID_STATE_TRANSITION';

export interface AppError {
  code: AppErrorCode;
  message: string;
  detail?: string;
}

// IPC request / response types

export interface PhysicalRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export interface DisplayInfo {
  monitorId: string;
  name: string;
  rcMonitor: PhysicalRect;
  dpiScale: number;
  isPrimary: boolean;
}

export interface WindowInfo {
  hwnd: number;
  title: string;
  width: number;
  height: number;
}

export interface CaptureSourcesResponse {
  displays: DisplayInfo[];
  windows: WindowInfo[];
}

export interface AudioDeviceInfo {
  deviceId: string;
  name: string;
  isDefault: boolean;
}

export interface AudioDevicesResponse {
  mics: AudioDeviceInfo[];
  hasDefaultLoopback: boolean;
}

export interface HotkeyStatus {
  toggleRecOk: boolean;
  conflicts: string[];
}

export type AppWindowTarget = 'recorder' | 'editor';

export type RegionSelectorMode = 'region' | 'displayPreview' | 'windowPreview';

export type CaptureSource =
  | { kind: 'display'; monitorId: string }
  | { kind: 'window'; hwnd: number }
  | { kind: 'region'; monitorId: string; x: number; y: number; width: number; height: number };

export interface StartRecordingRequest {
  source: CaptureSource;
  fps: 30 | 60;
  countdownSec: 0 | 3;
  captureSystemAudio: boolean;
  micDeviceId: string | null;
}

export interface StartRecordingResponse {
  sessionId: string;
}

export interface RecordingSummary {
  projectFilePath: string;
  projectDir: string;
  durationSec: number;
  pointerSampleCount: number;
  clickCount: number;
  stopReason: StopTrigger;
}

export interface SavedFileResponse {
  outputPath: string;
  fileSizeBytes: number;
}

export interface ProjectAssetUrls {
  videoUrl: string;
  systemAudioUrl: string | null;
  micAudioUrl: string | null;
  waveformUrl: string | null;
}

export interface LoadProjectResponse {
  project: ProjectSchema;
  assetUrls: ProjectAssetUrls;
}

export interface WaveformPeaksResponse {
  peaks: number[];
}

export interface SaveProjectResponse {
  updatedAt: string;
}

export interface HardwareEncoderReport {
  h264: string[];
  hevc: string[];
  preferredH264: string;
  preferredHevc: string;
}

export interface StartExportRequest {
  projectFilePath: string;
  outputPath: string;
  width: number;
  height: number;
  fps: number;
  format: ExportFormat;
  totalFrames: number;
  clips: TimelineClip[];
  audioMix: AudioMixConfig;
  appearance?: AppearanceConfig;
  cursor?: CursorConfig;
  zooms?: ZoomClip[];
  useNativeGpu?: boolean;
}

export interface StartExportResponse {
  exportId: string;
  frameStreamPort: number;
  authToken: string;
  selectedEncoder: string;
  decodeWidth: number;
  decodeHeight: number;
}

// Backend-to-frontend event payloads (10 events)

export type RecorderPhase = 'idle' | 'countdown' | 'recording' | 'paused' | 'stopped';

export interface RecorderStateChangedPayload {
  phase: RecorderPhase;
  countdownRemaining?: number;
  stopReason?: StopTrigger;
  summary?: RecordingSummary;
}

export interface RecorderTickPayload {
  elapsedSec: number;
  clickCount: number;
}

export interface RecorderAudioLevelPayload {
  micLevel: number;
  sysLevel: number;
}

export interface RecorderAudioAlertPayload {
  stream: 'mic' | 'system';
  status: 'reconnected' | 'lost';
  deviceName?: string;
}

export interface RecorderTargetWindowAlertPayload {
  kind: 'minimized' | 'restored' | 'closed';
  windowTitle: string;
  autoSavedSummary?: RecordingSummary;
}

export interface EditorOpenProjectPayload {
  projectFilePath: string;
  autoPlanZoom: boolean;
}

export interface ExportProgressPayload {
  exportId: string;
  encodedFrames: number;
  totalFrames: number;
  percent: number;
  speedFps: number;
  activeEncoder: string;
}

export interface AppEventMap {
  'recorder://state-changed': RecorderStateChangedPayload;
  'recorder://tick': RecorderTickPayload;
  'recorder://audio-level': RecorderAudioLevelPayload;
  'recorder://audio-alert': RecorderAudioAlertPayload;
  'recorder://target-window-alert': RecorderTargetWindowAlertPayload;
  'editor://open-project': EditorOpenProjectPayload;
  'media://encoders-probed': HardwareEncoderReport;
  'export://progress': ExportProgressPayload;
}

import { invoke } from '@tauri-apps/api/core';
import type {
  AppWindowTarget,
  AudioDevicesResponse,
  CaptureSourcesResponse,
  HardwareEncoderReport,
  HotkeyStatus,
  LoadProjectResponse,
  Marker,
  PointerTrackFile,
  ProjectSchema,
  RecordingSummary,
  RegionSelectorMode,
  SavedFileResponse,
  SaveProjectResponse,
  StartExportRequest,
  StartExportResponse,
  StartRecordingRequest,
  StartRecordingResponse,
  WaveformPeaksResponse,
} from '../core/types';

export const ipcClient = {
  // Capture commands (10)
  listCaptureSources: () => invoke<CaptureSourcesResponse>('list_capture_sources'),
  getHotkeyStatus: () => invoke<HotkeyStatus>('get_hotkey_status'),
  setRegionSelectorState: (args: {
    visible: boolean;
    monitorId?: string;
    passthrough: boolean;
    previewMode?: RegionSelectorMode;
    targetHwnd?: number;
    badgeLabel?: string;
  }) => invoke<void>('set_region_selector_state', args),
  switchAppWindow: (args: {
    target: AppWindowTarget;
    projectFilePath?: string;
    autoPlanZoom?: boolean;
  }) => invoke<void>('switch_app_window', args),
  setAppTheme: (args: { theme: 'light' | 'dark' }) => invoke<void>('set_app_theme', args),
  startRecording: (request: StartRecordingRequest) =>
    invoke<StartRecordingResponse>('start_recording', { request }),
  cancelCountdown: () => invoke<void>('cancel_countdown'),
  pauseRecording: () => invoke<void>('pause_recording'),
  resumeRecording: () => invoke<void>('resume_recording'),
  addLiveMarker: (args?: { label?: string }) => invoke<Marker>('add_live_marker', args ?? {}),
  stopRecording: () => invoke<RecordingSummary>('stop_recording'),

  // Audio commands (3)
  listAudioDevices: () => invoke<AudioDevicesResponse>('list_audio_devices'),
  setMicPreview: (args: { enabled: boolean; deviceId: string | null }) =>
    invoke<void>('set_mic_preview', args),
  loadWaveformPeaks: (args: { projectFilePath: string; bucketCount: number }) =>
    invoke<WaveformPeaksResponse>('load_waveform_peaks', args),

  // Project commands (4)
  saveRawRecording: (args: { projectFilePath: string; targetMp4Path: string }) =>
    invoke<SavedFileResponse>('save_raw_recording', args),
  loadProject: (args: { projectFilePath: string }) =>
    invoke<LoadProjectResponse>('load_project', args),
  loadPointerTrack: (args: { projectFilePath: string }) =>
    invoke<PointerTrackFile>('load_pointer_track', args),
  saveProject: (args: { projectFilePath: string; project: ProjectSchema }) =>
    invoke<SaveProjectResponse>('save_project', args),

  // Export commands (4)
  probeHardwareEncoders: (args?: { forceRefresh?: boolean }) =>
    invoke<HardwareEncoderReport>('probe_hardware_encoders', args ?? {}),
  startExportSession: (request: StartExportRequest) =>
    invoke<StartExportResponse>('start_export_session', { request }),
  finishExportSession: (args: { exportId: string }) =>
    invoke<SavedFileResponse>('finish_export_session', args),
  cancelExportSession: (args: { exportId: string }) =>
    invoke<void>('cancel_export_session', args),
};

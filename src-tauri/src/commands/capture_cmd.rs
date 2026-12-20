use std::path::PathBuf;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use parking_lot::{Condvar, Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::audio::{AudioCaptureConfig, AudioCaptureHandle, MicPreviewManager};
use crate::capture::disk_guard::{self, DiskSpaceGuardHandle, DiskSpaceProbe, DISK_POLL_INTERVAL};
pub use crate::capture::dpi::compute_region_crop;
use crate::capture::dpi::{
    get_window_dpi_scale, physical_rect_to_monitor_local_logical, LogicalRect,
};
use crate::capture::sources;
use crate::capture::wgc_session::{
    CapturedFrame, WgcSessionEvent, WgcSessionHandle, WgcTarget,
};
use crate::capture::window_affinity::{
    apply_cursor_passthrough, apply_window_stealth, evaluate_stealth_recording_policy,
    hide_floating_windows_if_unverified, init_fallback_tray, StealthRecordingAction, StealthState,
    RECORDER_ISLAND_LABEL, REGION_SELECTOR_LABEL,
};
use crate::clock::{RecorderPhase, RecordingClock};
use crate::commands::error::{AppError, AppErrorCode};
use crate::input::cursor_probe::CursorProbeHandle;
use crate::input::hotkeys::HotkeyRegistryState;
use crate::input::mouse_hook::MouseHookHandle;
use crate::media::hw_probe::EncoderProbeCache;
use crate::media::realtime_encoder::{RealtimeEncoderConfig, RealtimeEncoderHandle};
use crate::project::schema::{Marker, PointerEventRecord, PointerTrackFile, StopTrigger};
use crate::project::storage::{
    self, InitialProjectParams, CURRENT_SCHEMA_VERSION, PROJECT_FILE_NAME, RAW_VIDEO_NAME,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhysicalRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInfo {
    pub monitor_id: String,
    pub name: String,
    pub rc_monitor: PhysicalRect,
    pub dpi_scale: f64,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub hwnd: u64,
    pub title: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSourcesResponse {
    pub displays: Vec<DisplayInfo>,
    pub windows: Vec<WindowInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyStatus {
    pub toggle_rec_ok: bool,
    pub live_marker_ok: bool,
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AppWindowTarget {
    Recorder,
    Editor,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CaptureSource {
    Display {
        #[serde(rename = "monitorId")]
        monitor_id: String,
    },
    Window {
        hwnd: u64,
    },
    Region {
        #[serde(rename = "monitorId")]
        monitor_id: String,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StartRecordingRequest {
    pub source: CaptureSource,
    pub fps: u32,
    pub countdown_sec: u32,
    pub capture_system_audio: bool,
    pub mic_device_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StartRecordingResponse {
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RecordingSummary {
    pub project_file_path: String,
    pub project_dir: String,
    pub duration_sec: f64,
    pub pointer_sample_count: u64,
    pub click_count: u64,
    pub live_marker_count: u64,
    pub stop_reason: StopTrigger,
}

const EDITOR_MAIN_LABEL: &str = "editor-main";
const EVENT_STATE_CHANGED: &str = "recorder://state-changed";
const EVENT_LIVE_MARKER_ADDED: &str = "recorder://live-marker-added";
const EVENT_TARGET_WINDOW_ALERT: &str = "recorder://target-window-alert";
const EVENT_EDITOR_OPEN_PROJECT: &str = "editor://open-project";
const EVENT_REGION_MONITOR_BOUND: &str = "region-selector://monitor-bound";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum RegionSelectorMode {
    #[default]
    Region,
    DisplayPreview,
    WindowPreview,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct LogicalRectPayload {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl From<LogicalRect> for LogicalRectPayload {
    fn from(r: LogicalRect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RegionMonitorBoundPayload {
    monitor_id: String,
    dpi_scale: f64,
    passthrough: bool,
    mode: RegionSelectorMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview_rect: Option<LogicalRectPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    badge_label: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct EditorOpenProjectPayload {
    project_file_path: String,
    auto_plan_zoom: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecorderStateChangedPayload {
    phase: RecorderPhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    countdown_remaining: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop_reason: Option<StopTrigger>,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<RecordingSummary>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecorderLiveMarkerAddedPayload {
    marker: Marker,
    total_count: usize,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
enum TargetWindowAlertKind {
    Minimized,
    Restored,
    Closed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecorderTargetWindowAlertPayload {
    kind: TargetWindowAlertKind,
    window_title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    auto_saved_summary: Option<RecordingSummary>,
}

struct ActiveSession {
    session_id: String,
    project_dir: PathBuf,
    fps: u32,
    wgc: WgcSessionHandle,
    encoder: RealtimeEncoderHandle,
    audio: AudioCaptureHandle,
    mouse_hook: MouseHookHandle,
    cursor_probe: CursorProbeHandle,
    markers: Vec<Marker>,
    next_marker_seq: u64,
    window_watcher: Option<JoinHandle<()>>,
    disk_guard: Option<DiskSpaceGuardHandle>,
}

#[derive(Clone)]
struct RecordingOptions {
    source: CaptureSource,
    fps: u32,
    capture_system_audio: bool,
    mic_device_id: Option<String>,
}

struct CountdownToken {
    cancel: Arc<(Mutex<bool>, Condvar)>,
    generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PhaseTwoOutcome {
    Started,
    Stale,
}

fn claim_phase_two_slot(
    state: &mut ManagerState,
    expected_countdown_gen: Option<u64>,
) -> Result<PhaseTwoOutcome, AppError> {
    if let Some(expected_gen) = expected_countdown_gen {
        let matches_active = state
            .countdown
            .as_ref()
            .is_some_and(|t| t.generation == expected_gen && !*t.cancel.0.lock());
        if !matches_active {
            return Ok(PhaseTwoOutcome::Stale);
        }
        state.countdown = None;
    } else if state.active.is_some() || state.countdown.is_some() {
        return Err(AppError {
            code: AppErrorCode::InvalidStateTransition,
            message: "当前已有活跃的录制或倒计时会话".into(),
            detail: None,
        });
    }
    Ok(PhaseTwoOutcome::Started)
}

#[derive(Default)]
struct ManagerState {
    active: Option<ActiveSession>,
    countdown: Option<CountdownToken>,
    session_seq: u64,
    last_pointer_events: Vec<PointerEventRecord>,
}

struct RecordingManagerInner {
    clock: Arc<RecordingClock>,
    island_phys_rect: Arc<RwLock<Option<PhysicalRect>>>,
    state: Mutex<ManagerState>,
    disk_probe: DiskSpaceProbe,
}

impl Default for RecordingManagerInner {
    fn default() -> Self {
        Self {
            clock: Arc::new(RecordingClock::default()),
            island_phys_rect: Arc::new(RwLock::new(None)),
            state: Mutex::new(ManagerState::default()),
            disk_probe: disk_guard::default_disk_space_probe(),
        }
    }
}

/// 录制会话全局管理器，持有 `RecordingClock`、活跃采集句柄与待落盘轨迹缓存。
#[derive(Clone, Default)]
pub struct RecordingManager {
    inner: Arc<RecordingManagerInner>,
}

impl RecordingManager {
    #[cfg(test)]
    fn with_disk_probe(disk_probe: DiskSpaceProbe) -> Self {
        Self {
            inner: Arc::new(RecordingManagerInner {
                disk_probe,
                ..RecordingManagerInner::default()
            }),
        }
    }

    pub(crate) fn check_start_disk_space(&self, target_dir: &std::path::Path) -> Result<u64, AppError> {
        disk_guard::check_start_disk_space_with_probe(target_dir, &*self.inner.disk_probe)
    }

    #[allow(dead_code)] // 供 P1-T2 接入
    pub fn clock(&self) -> Arc<RecordingClock> {
        self.inner.clock.clone()
    }

    #[allow(dead_code)] // 供 P1-T2 接入
    pub fn take_last_pointer_events(&self) -> Vec<PointerEventRecord> {
        std::mem::take(&mut self.inner.state.lock().last_pointer_events)
    }

    #[allow(dead_code)] // 供 P1-T2 接入
    pub fn update_island_rect(&self, rect: Option<PhysicalRect>) {
        *self.inner.island_phys_rect.write() = rect;
    }

    #[allow(dead_code)] // 供 P1-T2 接入
    pub fn active_frame_channels(&self) -> Option<(Receiver<CapturedFrame>, Sender<Vec<u8>>)> {
        let state = self.inner.state.lock();
        state
            .active
            .as_ref()
            .map(|s| (s.wgc.frame_rx.clone(), s.wgc.recycle_tx.clone()))
    }

    fn refresh_island_rect(&self, app: &AppHandle) {
        let rect = app
            .get_webview_window(RECORDER_ISLAND_LABEL)
            .and_then(|win| {
                if !win.is_visible().unwrap_or(false) {
                    return None;
                }
                let pos = win.outer_position().ok()?;
                let size = win.outer_size().ok()?;
                Some(PhysicalRect {
                    left: pos.x,
                    top: pos.y,
                    right: pos.x.saturating_add(size.width as i32),
                    bottom: pos.y.saturating_add(size.height as i32),
                })
            });
        *self.inner.island_phys_rect.write() = rect;
    }

    fn cancel_countdown_internal(&self) -> Result<(), AppError> {
        let mut state = self.inner.state.lock();
        self.inner.clock.cancel_countdown()?;
        if let Some(token) = state.countdown.take() {
            let (lock, cvar) = &*token.cancel;
            *lock.lock() = true;
            cvar.notify_all();
        }
        Ok(())
    }

    fn begin_phase_two(
        &self,
        app: &AppHandle,
        session_id: String,
        options: &RecordingOptions,
        expected_countdown_gen: Option<u64>,
    ) -> Result<PhaseTwoOutcome, AppError> {
        // 在持锁与启动 WGC 之前完成编码器缓存读取/探测，避免阻塞状态锁或延迟首帧编码就绪
        let (preferred_h264, available_h264) = app
            .try_state::<EncoderProbeCache>()
            .and_then(|cache| cache.get_or_probe(false).ok())
            .map(|report| (report.preferred_h264, report.h264))
            .unwrap_or_else(|| ("libx264".to_string(), vec!["libx264".to_string()]));

        let mut state = self.inner.state.lock();
        if claim_phase_two_slot(&mut state, expected_countdown_gen)? == PhaseTwoOutcome::Stale {
            return Ok(PhaseTwoOutcome::Stale);
        }

        let (target, source_rect, window_title) = match resolve_capture_source(app, &options.source)
        {
            Ok(resolved) => resolved,
            Err(err) => {
                if expected_countdown_gen.is_some() {
                    self.inner.clock.reset_to_idle();
                }
                return Err(err);
            }
        };

        let projects_root = storage::default_projects_root();
        if let Err(err) = self.check_start_disk_space(&projects_root) {
            if expected_countdown_gen.is_some() {
                self.inner.clock.reset_to_idle();
            }
            return Err(err);
        }

        let project_dir = match storage::create_recording_project_dir(&projects_root) {
                Ok(dir) => dir,
                Err(err) => {
                    if expected_countdown_gen.is_some() {
                        self.inner.clock.reset_to_idle();
                    }
                    return Err(err);
                }
            };

        if let Err(err) = self.inner.clock.begin_recording() {
            let _ = std::fs::remove_dir_all(&project_dir);
            if expected_countdown_gen.is_some() {
                self.inner.clock.reset_to_idle();
            }
            return Err(err);
        }

        // 按 docs/TDD.md:220，若 WDA_EXCLUDEFROMCAPTURE 回读校验失败，进入 Recording 态前
        // 自动隐藏悬浮窗口并确保系统托盘兜底就绪，避免控制条出现在成片画面内。
        if let Some(stealth) = app.try_state::<StealthState>() {
            if evaluate_stealth_recording_policy(*stealth, true)
                == StealthRecordingAction::HideFloatingAndUseTray
            {
                hide_floating_windows_if_unverified(app, &stealth);
                if let Err(err) = init_fallback_tray(app) {
                    eprintln!("[stealth] failed to ensure fallback tray before recording: {err}");
                }
            }
        }
        self.refresh_island_rect(app);

        if let Some(preview) = app.try_state::<MicPreviewManager>() {
            preview.stop();
        }

        let mut wgc = match WgcSessionHandle::start(target, self.inner.clock.clone()) {
            Ok(handle) => handle,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&project_dir);
                self.inner.clock.reset_to_idle();
                return Err(err);
            }
        };

        let fps = options.fps.max(1);
        let encoder = match RealtimeEncoderHandle::start(
            RealtimeEncoderConfig {
                width: wgc.width(),
                height: wgc.height(),
                fps,
                output_path: project_dir.join(RAW_VIDEO_NAME),
                preferred_h264,
                available_h264,
            },
            wgc.frame_rx.clone(),
            wgc.recycle_tx.clone(),
            self.inner.clock.clone(),
        ) {
            Ok(handle) => handle,
            Err(err) => {
                wgc.stop();
                let _ = std::fs::remove_dir_all(&project_dir);
                self.inner.clock.reset_to_idle();
                return Err(err);
            }
        };

        let mouse_hook = match MouseHookHandle::install() {
            Ok(handle) => handle,
            Err(err) => {
                drop(encoder);
                wgc.stop();
                let _ = std::fs::remove_dir_all(&project_dir);
                self.inner.clock.reset_to_idle();
                return Err(err);
            }
        };

        let audio = AudioCaptureHandle::start(
            app.clone(),
            AudioCaptureConfig {
                project_dir: project_dir.clone(),
                capture_system_audio: options.capture_system_audio,
                mic_device_id: options.mic_device_id.clone(),
            },
            self.inner.clock.clone(),
        );

        let cursor_probe = CursorProbeHandle::start(
            source_rect,
            self.inner.clock.clone(),
            self.inner.island_phys_rect.clone(),
        );

        let window_watcher = if let Some(title) = window_title {
            let event_rx = wgc.event_rx.clone();
            let app_clone = app.clone();
            let manager_clone = self.clone();
            thread::Builder::new()
                .name("xstudio-window-watcher".into())
                .spawn(move || {
                    while let Ok(event) = event_rx.recv() {
                        match event {
                            WgcSessionEvent::Minimized => {
                                emit_target_window_alert(
                                    &app_clone,
                                    TargetWindowAlertKind::Minimized,
                                    title.clone(),
                                    None,
                                );
                            }
                            WgcSessionEvent::Restored => {
                                emit_target_window_alert(
                                    &app_clone,
                                    TargetWindowAlertKind::Restored,
                                    title.clone(),
                                    None,
                                );
                            }
                            WgcSessionEvent::Closed => {
                                if let Ok(summary) = manager_clone
                                    .finish_recording(&app_clone, StopTrigger::TargetClosed)
                                {
                                    emit_target_window_alert(
                                        &app_clone,
                                        TargetWindowAlertKind::Closed,
                                        title.clone(),
                                        Some(summary),
                                    );
                                }
                                break;
                            }
                        }
                    }
                })
                .ok()
        } else {
            None
        };

        let disk_guard = {
            let app_clone = app.clone();
            let manager_clone = self.clone();
            DiskSpaceGuardHandle::start(
                project_dir.clone(),
                DISK_POLL_INTERVAL,
                self.inner.disk_probe.clone(),
                move |free_bytes| {
                    eprintln!(
                        "[disk-guard] available disk space dropped to {} bytes (< {} bytes); triggering safe stop.",
                        free_bytes,
                        disk_guard::MIN_RECORDING_FREE_BYTES
                    );
                    if let Err(err) =
                        manager_clone.finish_recording(&app_clone, StopTrigger::LowDiskSpace)
                    {
                        eprintln!("[disk-guard] safe auto-stop failed: {err:?}");
                    }
                },
            )
            .ok()
        };

        state.active = Some(ActiveSession {
            session_id,
            project_dir,
            fps,
            wgc,
            encoder,
            audio,
            mouse_hook,
            cursor_probe,
            markers: Vec::new(),
            next_marker_seq: 1,
            window_watcher,
            disk_guard,
        });
        emit_state_changed(app, RecorderPhase::Recording, None, None, None);
        drop(state);

        Ok(PhaseTwoOutcome::Started)
    }

    pub(crate) fn finish_recording(
        &self,
        app: &AppHandle,
        stop_reason: StopTrigger,
    ) -> Result<RecordingSummary, AppError> {
        let active = {
            let mut state = self.inner.state.lock();
            let _ = self.inner.clock.stop()?;
            state.active.take()
        };

        let final_duration_ns = self.inner.clock.final_duration_ns();
        let duration_sec = self.inner.clock.final_duration_sec();

        let (
            project_file_path,
            project_dir_str,
            pointer_sample_count,
            click_count,
            live_marker_count,
            events,
        ) = if let Some(mut session) = active {
            if let Some(guard) = session.disk_guard.as_ref() {
                guard.signal_stop();
            }
            // 优先卸载全局鼠标钩子，确保停录 100ms 内完成卸载
            session.mouse_hook.stop();
            let probe_result = session.cursor_probe.stop();
            let width = session.wgc.width();
            let height = session.wgc.height();
            session.wgc.stop();

            if let Err(err) = session.encoder.stop(final_duration_ns) {
                eprintln!("[capture] realtime encoder stop reported error: {err:?}");
            }
            let audio_result = session.audio.stop(final_duration_ns);

            if let Some(watcher) = session.window_watcher.take() {
                if watcher.thread().id() != thread::current().id() {
                    let _ = watcher.join();
                }
            }
            if let Some(mut guard) = session.disk_guard.take() {
                guard.stop();
            }

            let pointer_track = PointerTrackFile {
                schema_version: CURRENT_SCHEMA_VERSION,
                capture_width: width,
                capture_height: height,
                stop_trigger: stop_reason,
                events: probe_result.events.clone(),
            };
            if let Err(err) =
                storage::save_pointer_track_atomic(&session.project_dir, &pointer_track)
            {
                eprintln!("[capture] failed to save pointer.json: {err:?}");
            }

            let title = session
                .project_dir
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("未命名录制")
                .to_string();
            let project = storage::build_initial_project(InitialProjectParams {
                project_id: session.session_id,
                title,
                width,
                height,
                fps: session.fps,
                duration_sec,
                has_system_audio: audio_result.has_system_audio,
                has_mic_audio: audio_result.has_mic_audio,
                markers: session.markers,
            });
            let project_file = session.project_dir.join(PROJECT_FILE_NAME);
            if let Err(err) = storage::save_project_atomic(&project_file, &project) {
                eprintln!("[capture] failed to save project.xsc: {err:?}");
            }

            let sample_count = probe_result.events.len() as u64;
            let marker_count = project.markers.len() as u64;
            (
                project_file.to_string_lossy().into_owned(),
                session.project_dir.to_string_lossy().into_owned(),
                sample_count,
                probe_result.click_count,
                marker_count,
                probe_result.events,
            )
        } else {
            (String::new(), String::new(), 0, 0, 0, Vec::new())
        };

        self.inner.state.lock().last_pointer_events = events;
        self.inner.clock.reset_to_idle();

        let summary = RecordingSummary {
            project_file_path,
            project_dir: project_dir_str,
            duration_sec,
            pointer_sample_count,
            click_count,
            live_marker_count,
            stop_reason,
        };

        if let Some(selector) = app.get_webview_window(REGION_SELECTOR_LABEL) {
            let _ = apply_cursor_passthrough(&selector, false);
            let _ = selector.hide();
        }
        // 若录制前因 WDA 降级隐藏了悬浮窗，安全停录完成后重新显示 recorder-island 以展示 RecordDoneCard。
        if !summary.project_file_path.is_empty() {
            if let Some(stealth) = app.try_state::<StealthState>() {
                if !stealth.is_all_verified() {
                    if let Some(island) = app.get_webview_window(RECORDER_ISLAND_LABEL) {
                        let _ = island.show();
                    }
                }
            }
        }
        if let Some(hotkeys) = app.try_state::<HotkeyRegistryState>() {
            hotkeys.set_showing_done_card(!summary.project_file_path.is_empty());
        }

        emit_state_changed(
            app,
            RecorderPhase::Idle,
            None,
            Some(stop_reason),
            Some(summary.clone()),
        );
        Ok(summary)
    }

    pub(crate) fn add_live_marker_internal(
        &self,
        app: &AppHandle,
        label: Option<String>,
    ) -> Result<Marker, AppError> {
        let time = self
            .inner
            .clock
            .sample_pts_sec(Instant::now())
            .ok_or_else(|| AppError {
                code: AppErrorCode::InvalidStateTransition,
                message: "仅允许在录制态且已捕获首帧后添加实时标记".into(),
                detail: None,
            })?;

        let (marker, total_count) = {
            let mut guard = self.inner.state.lock();
            let session = guard.active.as_mut().ok_or_else(|| AppError {
                code: AppErrorCode::InvalidStateTransition,
                message: "当前不存在活跃的录制会话".into(),
                detail: None,
            })?;
            let seq = session.next_marker_seq;
            session.next_marker_seq += 1;
            let marker_label = label
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("标记 {seq}"));
            let marker = Marker {
                id: format!("marker-{seq}"),
                time,
                label: marker_label,
            };
            session.markers.push(marker.clone());
            (marker, session.markers.len())
        };

        let _ = app.emit(
            EVENT_LIVE_MARKER_ADDED,
            RecorderLiveMarkerAddedPayload {
                marker: marker.clone(),
                total_count,
            },
        );
        Ok(marker)
    }
}

fn selector_dpi_scale(app: &AppHandle, fallback: f64) -> f64 {
    use windows::Win32::Foundation::HWND;

    let Some(window) = app.get_webview_window(REGION_SELECTOR_LABEL) else {
        return fallback;
    };
    let Ok(raw_hwnd) = window.hwnd() else {
        return fallback;
    };
    get_window_dpi_scale(HWND(raw_hwnd.0), fallback)
}

/// 通过 Win32 `SetWindowPos` 一次性原子对齐 `region-selector` 到单个物理显示器 `rcMonitor`。
/// 在异构 DPI 跨屏移动（含左/上负物理坐标副屏）时，二次调用可消除 `WM_DPICHANGED` 自动缩放引发的尺寸漂移。
fn align_selector_to_monitor_rect(window: &tauri::WebviewWindow, rect: PhysicalRect) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE};

    let width = ((rect.right as i64) - (rect.left as i64)).max(1) as i32;
    let height = ((rect.bottom as i64) - (rect.top as i64)).max(1) as i32;

    if let Ok(raw_hwnd) = window.hwnd() {
        let hwnd = HWND(raw_hwnd.0);
        // SAFETY: raw_hwnd 来自 Tauri 已创建的有效顶层窗口句柄。
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                width,
                height,
                SWP_NOACTIVATE,
            );
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                width,
                height,
                SWP_NOACTIVATE,
            );
        }
        return;
    }

    let _ = window.set_position(tauri::PhysicalPosition::new(rect.left, rect.top));
    let _ = window.set_size(tauri::PhysicalSize::new(width as u32, height as u32));
}

fn resolve_capture_source(
    app: &AppHandle,
    source: &CaptureSource,
) -> Result<(WgcTarget, PhysicalRect, Option<String>), AppError> {
    match source {
        CaptureSource::Display { monitor_id } => {
            let (handle, rect) = sources::find_monitor_handle(monitor_id).ok_or_else(|| {
                AppError {
                    code: AppErrorCode::CaptureSourceNotFound,
                    message: format!("未找到目标显示器: {monitor_id}"),
                    detail: None,
                }
            })?;
            Ok((WgcTarget::Monitor(handle), rect, None))
        }
        CaptureSource::Window { hwnd } => {
            if !sources::is_window_valid(*hwnd) {
                return Err(AppError {
                    code: AppErrorCode::CaptureSourceNotFound,
                    message: "目标窗口不存在或已关闭".into(),
                    detail: Some(format!("hwnd={hwnd}")),
                });
            }
            let rect = sources::get_window_physical_rect(*hwnd).ok_or_else(|| AppError {
                code: AppErrorCode::CaptureSourceNotFound,
                message: "无法获取目标窗口物理边界".into(),
                detail: Some(format!("hwnd={hwnd}")),
            })?;
            let title = sources::get_window_title(*hwnd).unwrap_or_else(|| "目标窗口".into());
            Ok((WgcTarget::Window(*hwnd), rect, Some(title)))
        }
        CaptureSource::Region {
            monitor_id,
            x,
            y,
            width,
            height,
        } => {
            let (handle, display) =
                sources::find_monitor_info(monitor_id).ok_or_else(|| AppError {
                    code: AppErrorCode::CaptureSourceNotFound,
                    message: format!("未找到目标显示器: {monitor_id}"),
                    detail: None,
                })?;
            let dpi_scale = selector_dpi_scale(app, display.dpi_scale);
            let (crop, source_rect) =
                compute_region_crop(display.rc_monitor, dpi_scale, *x, *y, *width, *height)?;
            Ok((WgcTarget::MonitorRegion { handle, crop }, source_rect, None))
        }
    }
}

fn emit_state_changed(
    app: &AppHandle,
    phase: RecorderPhase,
    countdown_remaining: Option<u32>,
    stop_reason: Option<StopTrigger>,
    summary: Option<RecordingSummary>,
) {
    let payload = RecorderStateChangedPayload {
        phase,
        countdown_remaining,
        stop_reason,
        summary,
    };
    let _ = app.emit(EVENT_STATE_CHANGED, payload);
}

fn emit_target_window_alert(
    app: &AppHandle,
    kind: TargetWindowAlertKind,
    window_title: String,
    auto_saved_summary: Option<RecordingSummary>,
) {
    let payload = RecorderTargetWindowAlertPayload {
        kind,
        window_title,
        auto_saved_summary,
    };
    let _ = app.emit(EVENT_TARGET_WINDOW_ALERT, payload);
}

/// 纯内存倒计时等待循环：返回 `true` 表示自然归零，`false` 表示被取消。
pub(crate) fn run_countdown_wait(
    countdown_sec: u32,
    cancel: &(Mutex<bool>, Condvar),
    tick_interval: Duration,
    mut on_tick: impl FnMut(u32),
) -> bool {
    let (lock, cvar) = cancel;
    for remaining in (1..=countdown_sec).rev() {
        let mut cancelled = lock.lock();
        if *cancelled {
            return false;
        }
        let _ = cvar.wait_for(&mut cancelled, tick_interval);
        if *cancelled {
            return false;
        }
        drop(cancelled);
        if remaining > 1 {
            on_tick(remaining - 1);
        }
    }
    !*lock.lock()
}

#[tauri::command]
pub fn list_capture_sources() -> Result<CaptureSourcesResponse, AppError> {
    Ok(CaptureSourcesResponse {
        displays: sources::list_displays(),
        windows: sources::list_windows(),
    })
}

#[tauri::command]
pub fn get_hotkey_status(state: State<'_, HotkeyRegistryState>) -> Result<HotkeyStatus, AppError> {
    Ok(state.status())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn set_region_selector_state(
    app: AppHandle,
    stealth: State<'_, StealthState>,
    visible: bool,
    monitor_id: Option<String>,
    passthrough: bool,
    preview_mode: Option<RegionSelectorMode>,
    target_hwnd: Option<u64>,
    badge_label: Option<String>,
) -> Result<(), AppError> {
    let window = app
        .get_webview_window(REGION_SELECTOR_LABEL)
        .ok_or_else(|| AppError {
            code: AppErrorCode::InvalidStateTransition,
            message: "未找到区域框选覆盖窗口".into(),
            detail: Some(REGION_SELECTOR_LABEL.into()),
        })?;

    if !visible {
        let _ = apply_cursor_passthrough(&window, false);
        let _ = window.hide();
        return Ok(());
    }

    let mode = preview_mode.unwrap_or(RegionSelectorMode::Region);
    // 全屏预览与单窗口高亮预览强制开启鼠标穿透，杜绝遮罩吞噬用户点击或抢占焦点。
    let effective_passthrough = match mode {
        RegionSelectorMode::Region => passthrough,
        RegionSelectorMode::DisplayPreview | RegionSelectorMode::WindowPreview => true,
    };

    let (display, preview_phys_rect) = match mode {
        RegionSelectorMode::WindowPreview => {
            let Some(hwnd) = target_hwnd.filter(|&h| h > 0) else {
                let _ = apply_cursor_passthrough(&window, false);
                let _ = window.hide();
                return Ok(());
            };
            let Some((disp, win_rect)) = sources::find_monitor_for_window(hwnd) else {
                let _ = apply_cursor_passthrough(&window, false);
                let _ = window.hide();
                return Ok(());
            };
            (disp, Some(win_rect))
        }
        RegionSelectorMode::Region | RegionSelectorMode::DisplayPreview => {
            let disp = sources::find_monitor_for_selector(monitor_id.as_deref()).ok_or_else(
                || AppError {
                    code: AppErrorCode::CaptureSourceNotFound,
                    message: "未找到可用的目标物理显示器".into(),
                    detail: monitor_id,
                },
            )?;
            let full_rect = if mode == RegionSelectorMode::DisplayPreview {
                Some(disp.rc_monitor)
            } else {
                None
            };
            (disp, full_rect)
        }
    };

    align_selector_to_monitor_rect(&window, display.rc_monitor);

    let verified = if stealth.region_selector_verified {
        apply_window_stealth(&window)
    } else {
        eprintln!("[stealth] region-selector startup verification was false; re-checking before show.");
        apply_window_stealth(&window)
    };
    if !verified {
        let _ = apply_cursor_passthrough(&window, false);
        let _ = window.hide();
        return Err(AppError {
            code: AppErrorCode::InvalidStateTransition,
            message: "区域框选窗口未通过防录制隐身校验".into(),
            detail: None,
        });
    }

    let _ = window.show();
    align_selector_to_monitor_rect(&window, display.rc_monitor);
    apply_cursor_passthrough(&window, effective_passthrough).map_err(|err| AppError {
        code: AppErrorCode::InvalidStateTransition,
        message: "切换区域框选窗口鼠标穿透状态失败".into(),
        detail: Some(err.to_string()),
    })?;

    // 保持悬浮录制岛位于区域框选覆盖层之上，确保开录/停止按钮始终可点击。
    if let Some(island) = app.get_webview_window(RECORDER_ISLAND_LABEL) {
        if island.is_visible().unwrap_or(false) {
            let _ = island.set_focus();
        }
    }

    let dpi_scale = selector_dpi_scale(&app, display.dpi_scale);
    let preview_rect = preview_phys_rect
        .and_then(|rect| physical_rect_to_monitor_local_logical(rect, display.rc_monitor, dpi_scale))
        .map(LogicalRectPayload::from);

    let _ = app.emit_to(
        REGION_SELECTOR_LABEL,
        EVENT_REGION_MONITOR_BOUND,
        RegionMonitorBoundPayload {
            monitor_id: display.monitor_id,
            dpi_scale,
            passthrough: effective_passthrough,
            mode,
            preview_rect,
            badge_label,
        },
    );
    Ok(())
}

#[tauri::command]
pub fn set_app_theme(app: AppHandle, theme: String) -> Result<(), AppError> {
    let normalized = if theme == "dark" { "dark" } else { "light" };
    let native_theme = if normalized == "dark" {
        tauri::Theme::Dark
    } else {
        tauri::Theme::Light
    };
    for (_label, window) in app.webview_windows() {
        let _ = window.set_theme(Some(native_theme));
    }
    let _ = app.emit(
        "app://theme-changed",
        serde_json::json!({ "theme": normalized }),
    );
    Ok(())
}

#[tauri::command]
pub fn switch_app_window(
    app: AppHandle,
    target: AppWindowTarget,
    project_file_path: Option<String>,
    auto_plan_zoom: Option<bool>,
) -> Result<(), AppError> {
    if let Some(hotkeys) = app.try_state::<HotkeyRegistryState>() {
        hotkeys.set_showing_done_card(false);
    }
    match target {
        AppWindowTarget::Editor => {
            if let Some(selector) = app.get_webview_window(REGION_SELECTOR_LABEL) {
                let _ = apply_cursor_passthrough(&selector, false);
                let _ = selector.hide();
            }
            if let Some(recorder) = app.get_webview_window(RECORDER_ISLAND_LABEL) {
                let _ = recorder.hide();
            }
            let editor = app.get_webview_window(EDITOR_MAIN_LABEL).ok_or_else(|| AppError {
                code: AppErrorCode::InvalidStateTransition,
                message: "未找到编辑器主窗口".into(),
                detail: Some(EDITOR_MAIN_LABEL.into()),
            })?;
            let _ = editor.show();
            let _ = editor.set_focus();
            if let Some(path) = project_file_path {
                let _ = app.emit_to(
                    EDITOR_MAIN_LABEL,
                    EVENT_EDITOR_OPEN_PROJECT,
                    EditorOpenProjectPayload {
                        project_file_path: path,
                        auto_plan_zoom: auto_plan_zoom.unwrap_or(false),
                    },
                );
            }
            Ok(())
        }
        AppWindowTarget::Recorder => {
            if let Some(editor) = app.get_webview_window(EDITOR_MAIN_LABEL) {
                let _ = editor.hide();
            }
            let recorder = app
                .get_webview_window(RECORDER_ISLAND_LABEL)
                .ok_or_else(|| AppError {
                    code: AppErrorCode::InvalidStateTransition,
                    message: "未找到悬浮录制岛窗口".into(),
                    detail: Some(RECORDER_ISLAND_LABEL.into()),
                })?;
            if apply_window_stealth(&recorder) {
                let _ = recorder.show();
                let _ = recorder.set_focus();
                let _ = app.emit_to(RECORDER_ISLAND_LABEL, "recorder://shown", ());
            } else {
                let _ = recorder.hide();
                eprintln!("[stealth] WDA_EXCLUDEFROMCAPTURE verification failed before showing recorder-island; keeping window hidden.");
            }
            Ok(())
        }
    }
}

#[tauri::command]
pub fn start_recording(
    app: AppHandle,
    state: State<'_, RecordingManager>,
    request: StartRecordingRequest,
) -> Result<StartRecordingResponse, AppError> {
    if let Some(hotkeys) = app.try_state::<HotkeyRegistryState>() {
        hotkeys.set_showing_done_card(false);
    }

    // 进入倒计时或录制前先校验目标工程分区可用空间 >= 500 MB（零目录、零进程、零钩子）
    state.check_start_disk_space(&storage::default_projects_root())?;

    if request.countdown_sec > 0 {
        // 预先校验目标源有效性，但不启动 WGC、不挂载钩子、不创建任何磁盘目录
        let _ = resolve_capture_source(&app, &request.source)?;

        let (session_id, generation, cancel) = {
            let mut guard = state.inner.state.lock();
            state.inner.clock.enter_countdown()?;
            guard.session_seq += 1;
            let seq = guard.session_seq;
            let sid = format!("rec-{seq}");
            let cancel = Arc::new((Mutex::new(false), Condvar::new()));
            guard.countdown = Some(CountdownToken {
                cancel: cancel.clone(),
                generation: seq,
            });
            (sid, seq, cancel)
        };

        emit_state_changed(
            &app,
            RecorderPhase::Countdown,
            Some(request.countdown_sec),
            None,
            None,
        );

        let manager = state.inner().clone();
        let app_clone = app.clone();
        let sid_clone = session_id.clone();
        let options = RecordingOptions {
            source: request.source.clone(),
            fps: request.fps,
            capture_system_audio: request.capture_system_audio,
            mic_device_id: request.mic_device_id.clone(),
        };
        let countdown_sec = request.countdown_sec;

        if let Err(err) = thread::Builder::new()
            .name("xstudio-countdown".into())
            .spawn(move || {
                let completed = run_countdown_wait(
                    countdown_sec,
                    &cancel,
                    Duration::from_secs(1),
                    |remaining| {
                        emit_state_changed(
                            &app_clone,
                            RecorderPhase::Countdown,
                            Some(remaining),
                            None,
                            None,
                        );
                    },
                );
                if !completed {
                    return;
                }
                match manager.begin_phase_two(&app_clone, sid_clone, &options, Some(generation)) {
                    Ok(PhaseTwoOutcome::Started) | Ok(PhaseTwoOutcome::Stale) => {}
                    Err(err) => {
                        eprintln!("[capture] phase-two recording start failed: {err:?}");
                        emit_state_changed(&app_clone, RecorderPhase::Idle, None, None, None);
                    }
                }
            })
        {
            let _ = state.cancel_countdown_internal();
            return Err(AppError {
                code: AppErrorCode::InvalidStateTransition,
                message: "无法启动倒计时线程".into(),
                detail: Some(err.to_string()),
            });
        }

        return Ok(StartRecordingResponse { session_id });
    }

    let session_id = {
        let mut guard = state.inner.state.lock();
        guard.session_seq += 1;
        format!("rec-{}", guard.session_seq)
    };
    let options = RecordingOptions {
        source: request.source,
        fps: request.fps,
        capture_system_audio: request.capture_system_audio,
        mic_device_id: request.mic_device_id,
    };
    state.begin_phase_two(&app, session_id.clone(), &options, None)?;
    Ok(StartRecordingResponse { session_id })
}

#[tauri::command]
pub fn cancel_countdown(
    app: AppHandle,
    state: State<'_, RecordingManager>,
) -> Result<(), AppError> {
    state.cancel_countdown_internal()?;
    emit_state_changed(&app, RecorderPhase::Idle, None, None, None);
    Ok(())
}

#[tauri::command]
pub fn pause_recording(
    app: AppHandle,
    state: State<'_, RecordingManager>,
) -> Result<(), AppError> {
    state.inner.clock.pause()?;
    emit_state_changed(&app, RecorderPhase::Paused, None, None, None);
    Ok(())
}

#[tauri::command]
pub fn resume_recording(
    app: AppHandle,
    state: State<'_, RecordingManager>,
) -> Result<(), AppError> {
    state.inner.clock.resume()?;
    emit_state_changed(&app, RecorderPhase::Recording, None, None, None);
    Ok(())
}

#[tauri::command]
pub fn add_live_marker(
    app: AppHandle,
    state: State<'_, RecordingManager>,
    label: Option<String>,
) -> Result<Marker, AppError> {
    state.add_live_marker_internal(&app, label)
}

#[tauri::command]
pub fn stop_recording(
    app: AppHandle,
    state: State<'_, RecordingManager>,
) -> Result<RecordingSummary, AppError> {
    state.finish_recording(&app, StopTrigger::IslandButton)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::wgc_session::CropRect;
    use serde_json::json;

    #[test]
    fn serializes_capture_source_tagged_enum_and_request() {
        let req = StartRecordingRequest {
            source: CaptureSource::Region {
                monitor_id: "DISPLAY1".into(),
                x: 100.0,
                y: 80.0,
                width: 1280.0,
                height: 720.0,
            },
            fps: 60,
            countdown_sec: 3,
            capture_system_audio: true,
            mic_device_id: None,
        };
        let val = serde_json::to_value(&req).unwrap();
        assert_eq!(
            val,
            json!({
                "source": {
                    "kind": "region",
                    "monitorId": "DISPLAY1",
                    "x": 100.0,
                    "y": 80.0,
                    "width": 1280.0,
                    "height": 720.0
                },
                "fps": 60,
                "countdownSec": 3,
                "captureSystemAudio": true,
                "micDeviceId": null
            })
        );
    }

    #[test]
    fn cancelling_countdown_leaves_zero_disk_residue_and_skips_phase_two() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        let manager = RecordingManager::default();
        let cancel = Arc::new((Mutex::new(false), Condvar::new()));
        {
            let mut guard = manager.inner.state.lock();
            manager.inner.clock.enter_countdown().unwrap();
            guard.countdown = Some(CountdownToken {
                cancel: cancel.clone(),
                generation: 1,
            });
        }
        assert_eq!(manager.clock().phase(), RecorderPhase::Countdown);

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let target_dir = std::env::temp_dir().join(format!("xstudio-countdown-test-{unique}"));
        assert!(!target_dir.exists());

        let phase_two_called = Arc::new(AtomicBool::new(false));
        let called_clone = phase_two_called.clone();
        let dir_clone = target_dir.clone();
        let cancel_clone = cancel.clone();

        let handle = thread::spawn(move || {
            let completed =
                run_countdown_wait(3, &cancel_clone, Duration::from_secs(5), |_| {});
            if completed {
                called_clone.store(true, Ordering::SeqCst);
                let _ = std::fs::create_dir_all(&dir_clone);
            }
        });

        thread::sleep(Duration::from_millis(20));
        manager.cancel_countdown_internal().unwrap();
        handle.join().unwrap();

        assert_eq!(manager.clock().phase(), RecorderPhase::Idle);
        assert!(!phase_two_called.load(Ordering::SeqCst));
        assert!(!target_dir.exists());
    }

    #[test]
    fn stale_countdown_generation_does_not_reset_active_generation_clock() {
        let manager = RecordingManager::default();
        let cancel_gen2 = Arc::new((Mutex::new(false), Condvar::new()));
        {
            let mut guard = manager.inner.state.lock();
            manager.inner.clock.enter_countdown().unwrap();
            guard.countdown = Some(CountdownToken {
                cancel: cancel_gen2,
                generation: 2,
            });
        }

        // 旧代 generation=1 返回 Stale，且不破坏 generation=2 与 clock 状态
        {
            let mut guard = manager.inner.state.lock();
            assert_eq!(
                claim_phase_two_slot(&mut guard, Some(1)).unwrap(),
                PhaseTwoOutcome::Stale
            );
            assert!(guard.countdown.as_ref().is_some_and(|t| t.generation == 2));
        }
        assert_eq!(manager.clock().phase(), RecorderPhase::Countdown);

        // 当前代 generation=2 可正常认领
        {
            let mut guard = manager.inner.state.lock();
            assert_eq!(
                claim_phase_two_slot(&mut guard, Some(2)).unwrap(),
                PhaseTwoOutcome::Started
            );
            assert!(guard.countdown.is_none());
        }
    }

    #[test]
    fn compute_region_crop_scales_dpi_aligns_even_and_rejects_invalid() {
        let mon = PhysicalRect {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        // 150% DPI: (100, 50, 201, 101) -> (150, 75, 302, 152)
        let (crop, src_rect) = compute_region_crop(mon, 1.5, 100.0, 50.0, 201.0, 101.0).unwrap();
        assert_eq!(
            crop,
            CropRect {
                x: 150,
                y: 75,
                width: 302,
                height: 152
            }
        );
        assert_eq!(
            src_rect,
            PhysicalRect {
                left: -1770,
                top: 75,
                right: -1468,
                bottom: 227
            }
        );

        // 100% DPI 奇数尺寸向下对齐到偶数
        let (odd_crop, _) = compute_region_crop(mon, 1.0, 10.0, 10.0, 161.0, 121.0).unwrap();
        assert_eq!((odd_crop.width, odd_crop.height), (160, 120));

        // 非整数 DPI 贴边：2560x1440 @ 150%，逻辑宽 1707 * 1.5 = 2560.5 -> round 2561 -> 偶数对齐 2560 合法
        let mon_qhd = PhysicalRect {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        let (qhd_crop, _) = compute_region_crop(mon_qhd, 1.5, 0.0, 0.0, 1707.0, 960.0).unwrap();
        assert_eq!((qhd_crop.width, qhd_crop.height), (2560, 1440));
        // 对齐后仍超出边界（1708 * 1.5 = 2562 > 2560）拒绝
        assert_eq!(
            compute_region_crop(mon_qhd, 1.5, 0.0, 0.0, 1708.0, 960.0)
                .unwrap_err()
                .code,
            AppErrorCode::InvalidRegionBounds
        );

        // 小于 160x120 拒绝
        assert_eq!(
            compute_region_crop(mon, 1.0, 0.0, 0.0, 159.0, 120.0)
                .unwrap_err()
                .code,
            AppErrorCode::InvalidRegionBounds
        );
        assert_eq!(
            compute_region_crop(mon, 1.0, 0.0, 0.0, 160.0, 119.0)
                .unwrap_err()
                .code,
            AppErrorCode::InvalidRegionBounds
        );

        // 负坐标或越界拒绝
        assert_eq!(
            compute_region_crop(mon, 1.0, -1.0, 0.0, 200.0, 200.0)
                .unwrap_err()
                .code,
            AppErrorCode::InvalidRegionBounds
        );
        assert_eq!(
            compute_region_crop(mon, 1.0, 1800.0, 0.0, 200.0, 200.0)
                .unwrap_err()
                .code,
            AppErrorCode::InvalidRegionBounds
        );
    }

    #[test]
    fn start_disk_space_precheck_blocks_below_500mb_without_state_or_dir_pollution() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let nonexistent_root =
            std::env::temp_dir().join(format!("xstudio-low-disk-start-{unique}"));
        assert!(!nonexistent_root.exists());

        let low_manager =
            RecordingManager::with_disk_probe(Arc::new(|_| Ok(disk_guard::MIN_START_FREE_BYTES - 1)));
        let err = low_manager
            .check_start_disk_space(&nonexistent_root)
            .unwrap_err();
        assert_eq!(err.code, AppErrorCode::InsufficientDiskSpace);
        assert_eq!(low_manager.clock().phase(), RecorderPhase::Idle);
        assert!(!nonexistent_root.exists());

        let ok_manager =
            RecordingManager::with_disk_probe(Arc::new(|_| Ok(disk_guard::MIN_START_FREE_BYTES)));
        assert_eq!(
            ok_manager
                .check_start_disk_space(&nonexistent_root)
                .unwrap(),
            disk_guard::MIN_START_FREE_BYTES
        );
        assert!(!nonexistent_root.exists());
    }

    #[test]
    fn low_disk_space_guard_auto_stops_recording_and_paused_with_summary() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        for start_paused in [false, true] {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let project_dir = std::env::temp_dir()
                .join(format!("xstudio-low-disk-stop-{start_paused}-{unique}.xstudio"));
            std::fs::create_dir_all(&project_dir).unwrap();

            let clock = Arc::new(RecordingClock::new());
            let t0 = Instant::now();
            clock.begin_recording().unwrap();
            assert!(clock.anchor_first_frame(t0));
            if start_paused {
                clock.pause_at(t0 + Duration::from_millis(300)).unwrap();
                assert_eq!(clock.phase(), RecorderPhase::Paused);
            } else {
                assert_eq!(clock.phase(), RecorderPhase::Recording);
            }

            let free_bytes = Arc::new(AtomicU64::new(disk_guard::MIN_RECORDING_FREE_BYTES + 1024));
            let probe_bytes = free_bytes.clone();
            let probe: DiskSpaceProbe =
                Arc::new(move |_| Ok(probe_bytes.load(Ordering::Acquire)));

            let summary_slot: Arc<Mutex<Option<RecordingSummary>>> = Arc::new(Mutex::new(None));
            let summary_out = summary_slot.clone();
            let clock_cb = clock.clone();
            let dir_cb = project_dir.clone();

            let mut guard = DiskSpaceGuardHandle::start(
                project_dir.clone(),
                Duration::from_millis(15),
                probe,
                move |_| {
                    let _ = clock_cb.stop();
                    let duration_sec = clock_cb.final_duration_sec();
                    let pointer_track = PointerTrackFile {
                        schema_version: CURRENT_SCHEMA_VERSION,
                        capture_width: 1920,
                        capture_height: 1080,
                        stop_trigger: StopTrigger::LowDiskSpace,
                        events: Vec::new(),
                    };
                    storage::save_pointer_track_atomic(&dir_cb, &pointer_track).unwrap();

                    let project = storage::build_initial_project(InitialProjectParams {
                        project_id: "low-disk-test".into(),
                        title: "Low Disk".into(),
                        width: 1920,
                        height: 1080,
                        fps: 60,
                        duration_sec,
                        has_system_audio: false,
                        has_mic_audio: false,
                        markers: Vec::new(),
                    });
                    let project_file = dir_cb.join(PROJECT_FILE_NAME);
                    storage::save_project_atomic(&project_file, &project).unwrap();
                    clock_cb.reset_to_idle();

                    *summary_out.lock() = Some(RecordingSummary {
                        project_file_path: project_file.to_string_lossy().into_owned(),
                        project_dir: dir_cb.to_string_lossy().into_owned(),
                        duration_sec,
                        pointer_sample_count: 0,
                        click_count: 0,
                        live_marker_count: 0,
                        stop_reason: StopTrigger::LowDiskSpace,
                    });
                },
            )
            .unwrap();

            // 跌破 200 MB
            free_bytes.store(disk_guard::MIN_RECORDING_FREE_BYTES - 1, Ordering::Release);

            let deadline = Instant::now() + Duration::from_secs(1);
            while summary_slot.lock().is_none() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }

            let summary = summary_slot
                .lock()
                .take()
                .expect("low disk guard should trigger auto stop");
            assert_eq!(summary.stop_reason, StopTrigger::LowDiskSpace);
            let payload = RecorderStateChangedPayload {
                phase: RecorderPhase::Idle,
                countdown_remaining: None,
                stop_reason: Some(StopTrigger::LowDiskSpace),
                summary: Some(summary.clone()),
            };
            let payload_json = serde_json::to_value(&payload).unwrap();
            assert_eq!(payload_json["stopReason"], "lowDiskSpace");
            assert_eq!(payload_json["summary"]["stopReason"], "lowDiskSpace");
            assert_eq!(clock.phase(), RecorderPhase::Idle);

            let (_, loaded_proj, _) =
                storage::load_project_from_disk(std::path::Path::new(&summary.project_file_path))
                    .unwrap();
            assert_eq!(loaded_proj.project_id, "low-disk-test");
            let loaded_ptr =
                storage::load_pointer_track_from_disk(std::path::Path::new(&summary.project_file_path))
                    .unwrap();
            assert_eq!(loaded_ptr.stop_trigger, StopTrigger::LowDiskSpace);

            guard.stop();
            let _ = std::fs::remove_dir_all(&project_dir);
        }
    }
}

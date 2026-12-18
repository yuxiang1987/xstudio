use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::bounded;
use parking_lot::Mutex;
use serde::Deserialize;
use tauri::{AppHandle, Emitter, Listener, Manager};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_M, VK_R,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_HOTKEY, WM_QUIT, WM_USER,
};

use crate::capture::window_affinity::RECORDER_ISLAND_LABEL;
use crate::clock::RecorderPhase;
use crate::commands::capture_cmd::{HotkeyStatus, RecordingManager};
use crate::project::schema::StopTrigger;

const HOTKEY_ID_TOGGLE_REC: i32 = 1;
const HOTKEY_ID_LIVE_MARKER: i32 = 2;
const HOTKEY_INIT_TIMEOUT: Duration = Duration::from_secs(2);
const EDITOR_MAIN_LABEL: &str = "editor-main";
const EVENT_HOTKEY_START: &str = "recorder://hotkey-start";
const EVENT_EDITOR_ADD_MARKER: &str = "editor://shortcut-add-marker";
const EVENT_DONE_CARD_CHANGED: &str = "recorder://done-card-changed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    Ignore,
    StartRecording,
    StopRecording,
    AddLiveMarker,
    EmitEditorShortcutAddMarker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyContext {
    pub phase: RecorderPhase,
    pub island_visible: bool,
    pub showing_done_card: bool,
    pub editor_active: bool,
    pub export_in_progress: bool,
}

/// `Ctrl + Alt + R` 作用域守卫纯逻辑：
/// 仅当（a）`recorder-island` 可见、未展示 `RecordDoneCard`、编辑器未激活且 `phase == Idle`（开录），
/// 或（b）`phase == Recording || Paused`（停录）时生效；离线导出进行中严格忽略。
pub fn evaluate_toggle_rec(ctx: HotkeyContext) -> HotkeyAction {
    if ctx.export_in_progress {
        return HotkeyAction::Ignore;
    }
    match ctx.phase {
        RecorderPhase::Recording | RecorderPhase::Paused => HotkeyAction::StopRecording,
        RecorderPhase::Idle => {
            if ctx.island_visible && !ctx.showing_done_card && !ctx.editor_active {
                HotkeyAction::StartRecording
            } else {
                HotkeyAction::Ignore
            }
        }
        RecorderPhase::Countdown | RecorderPhase::Stopped => HotkeyAction::Ignore,
    }
}

/// `Ctrl + Alt + M` 作用域守卫纯逻辑：
/// `phase == Recording` 时写入实时标记；`phase == Idle` 且 `editor-main` 激活聚焦时向编辑器发射打点事件。
pub fn evaluate_live_marker(ctx: HotkeyContext) -> HotkeyAction {
    match ctx.phase {
        RecorderPhase::Recording => HotkeyAction::AddLiveMarker,
        RecorderPhase::Idle if ctx.editor_active => HotkeyAction::EmitEditorShortcutAddMarker,
        _ => HotkeyAction::Ignore,
    }
}

#[derive(Deserialize)]
struct DoneCardChangedPayload {
    visible: bool,
}

struct HotkeyInner {
    status: HotkeyStatus,
    thread_id: Mutex<Option<u32>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    showing_done_card: AtomicBool,
    active_exports: Mutex<HashSet<String>>,
}

impl HotkeyInner {
    fn shutdown(&self) {
        if let Some(tid) = self.thread_id.lock().take() {
            // SAFETY: tid 为运行中的热键线程 ID，投递 WM_QUIT 使其退出消息循环并执行 UnregisterHotKey。
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.thread.lock().take() {
            let _ = handle.join();
        }
    }
}

impl Drop for HotkeyInner {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 独立全局热键线程管理器，与 `WH_MOUSE_LL` 钩子生命周期完全解耦。
#[derive(Clone)]
pub struct HotkeyRegistryState {
    inner: Arc<HotkeyInner>,
}

impl HotkeyRegistryState {
    /// 启动独立热键线程并注册 `Ctrl+Alt+R` / `Ctrl+Alt+M`。
    /// 即使热键被其他软件占用也不返回错误或阻塞应用启动。
    pub fn start(app: AppHandle) -> Self {
        // 使用零容量同步通道（对齐 mouse_hook.rs），确保超时 drop(init_rx) 后子线程 send 必失败并确定性注销退出。
        let (init_tx, init_rx) = bounded::<(Option<u32>, HotkeyStatus)>(0);
        let app_for_thread = app.clone();

        let spawned = thread::Builder::new()
            .name("xstudio-hotkeys".into())
            .spawn(move || {
                // SAFETY: 预创建线程消息队列，避免 PostThreadMessageW 早于 GetMessageW 丢失 WM_QUIT。
                unsafe {
                    let mut msg = MSG::default();
                    let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
                }

                let mods = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
                // SAFETY: 在独立消息循环线程中注册进程无关的全局热键。
                let toggle_rec_ok =
                    unsafe { RegisterHotKey(None, HOTKEY_ID_TOGGLE_REC, mods, VK_R.0 as u32) }
                        .is_ok();
                let live_marker_ok =
                    unsafe { RegisterHotKey(None, HOTKEY_ID_LIVE_MARKER, mods, VK_M.0 as u32) }
                        .is_ok();

                let mut conflicts = Vec::new();
                if !toggle_rec_ok {
                    conflicts.push("Ctrl+Alt+R".to_string());
                }
                if !live_marker_ok {
                    conflicts.push("Ctrl+Alt+M".to_string());
                }

                let status = HotkeyStatus {
                    toggle_rec_ok,
                    live_marker_ok,
                    conflicts,
                };

                if !toggle_rec_ok && !live_marker_ok {
                    let _ = init_tx.send((None, status));
                    return;
                }

                // SAFETY: 获取当前热键线程 ID。
                let tid = unsafe { GetCurrentThreadId() };
                if init_tx.send((Some(tid), status)).is_err() {
                    unsafe {
                        if toggle_rec_ok {
                            let _ = UnregisterHotKey(None, HOTKEY_ID_TOGGLE_REC);
                        }
                        if live_marker_ok {
                            let _ = UnregisterHotKey(None, HOTKEY_ID_LIVE_MARKER);
                        }
                    }
                    return;
                }

                let mut msg = MSG::default();
                // SAFETY: 阻塞泵取线程消息直至收到 WM_QUIT 或错误。
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                        if msg.message == WM_HOTKEY {
                            match msg.wParam.0 as i32 {
                                HOTKEY_ID_TOGGLE_REC => dispatch_toggle_rec(&app_for_thread),
                                HOTKEY_ID_LIVE_MARKER => dispatch_live_marker(&app_for_thread),
                                _ => {}
                            }
                        }
                    }
                    if toggle_rec_ok {
                        let _ = UnregisterHotKey(None, HOTKEY_ID_TOGGLE_REC);
                    }
                    if live_marker_ok {
                        let _ = UnregisterHotKey(None, HOTKEY_ID_LIVE_MARKER);
                    }
                }
            });

        let (thread_id, status, handle) = match spawned {
            Ok(handle) => match init_rx.recv_timeout(HOTKEY_INIT_TIMEOUT) {
                Ok((tid, status)) => (tid, status, if tid.is_some() { Some(handle) } else { None }),
                Err(_) => {
                    drop(init_rx);
                    (
                        None,
                        HotkeyStatus {
                            toggle_rec_ok: false,
                            live_marker_ok: false,
                            conflicts: vec!["Ctrl+Alt+R".to_string(), "Ctrl+Alt+M".to_string()],
                        },
                        None,
                    )
                }
            },
            Err(err) => {
                eprintln!("[hotkeys] failed to spawn hotkey thread: {err}");
                (
                    None,
                    HotkeyStatus {
                        toggle_rec_ok: false,
                        live_marker_ok: false,
                        conflicts: vec!["Ctrl+Alt+R".to_string(), "Ctrl+Alt+M".to_string()],
                    },
                    None,
                )
            }
        };

        let inner = Arc::new(HotkeyInner {
            status,
            thread_id: Mutex::new(thread_id),
            thread: Mutex::new(handle),
            showing_done_card: AtomicBool::new(false),
            active_exports: Mutex::new(HashSet::new()),
        });

        let inner_weak = Arc::downgrade(&inner);
        app.listen(EVENT_DONE_CARD_CHANGED, move |event| {
            if let Some(inner_ref) = inner_weak.upgrade() {
                if let Ok(payload) = serde_json::from_str::<DoneCardChangedPayload>(event.payload())
                {
                    inner_ref
                        .showing_done_card
                        .store(payload.visible, Ordering::Release);
                }
            }
        });

        Self { inner }
    }

    pub fn status(&self) -> HotkeyStatus {
        self.inner.status.clone()
    }

    pub fn set_showing_done_card(&self, visible: bool) {
        self.inner.showing_done_card.store(visible, Ordering::Release);
    }

    pub fn is_showing_done_card(&self) -> bool {
        self.inner.showing_done_card.load(Ordering::Acquire)
    }

    pub fn mark_export_started(&self, export_id: String) {
        self.inner.active_exports.lock().insert(export_id);
    }

    pub fn mark_export_ended(&self, export_id: &str) {
        self.inner.active_exports.lock().remove(export_id);
    }

    pub fn is_export_in_progress(&self) -> bool {
        !self.inner.active_exports.lock().is_empty()
    }

    pub fn shutdown(&self) {
        self.inner.shutdown();
    }
}

fn build_context(app: &AppHandle) -> HotkeyContext {
    let phase = app
        .try_state::<RecordingManager>()
        .map(|m| m.clock().phase())
        .unwrap_or(RecorderPhase::Idle);
    let island_visible = app
        .get_webview_window(RECORDER_ISLAND_LABEL)
        .is_some_and(|w| w.is_visible().unwrap_or(false));
    let editor_active = app.get_webview_window(EDITOR_MAIN_LABEL).is_some_and(|w| {
        w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false)
    });
    let (showing_done_card, export_in_progress) = app
        .try_state::<HotkeyRegistryState>()
        .map(|s| (s.is_showing_done_card(), s.is_export_in_progress()))
        .unwrap_or((false, false));

    HotkeyContext {
        phase,
        island_visible,
        showing_done_card,
        editor_active,
        export_in_progress,
    }
}

fn dispatch_toggle_rec(app: &AppHandle) {
    match evaluate_toggle_rec(build_context(app)) {
        HotkeyAction::StartRecording => {
            let _ = app.emit_to(RECORDER_ISLAND_LABEL, EVENT_HOTKEY_START, ());
        }
        HotkeyAction::StopRecording => {
            if let Some(manager) = app.try_state::<RecordingManager>() {
                let manager_clone = manager.inner().clone();
                let app_clone = app.clone();
                let _ = thread::Builder::new()
                    .name("xstudio-hotkey-stop".into())
                    .spawn(move || {
                        let _ = manager_clone.finish_recording(&app_clone, StopTrigger::Hotkey);
                    });
            }
        }
        _ => {}
    }
}

fn dispatch_live_marker(app: &AppHandle) {
    match evaluate_live_marker(build_context(app)) {
        HotkeyAction::AddLiveMarker => {
            if let Some(manager) = app.try_state::<RecordingManager>() {
                let _ = manager.add_live_marker_internal(app, None);
            }
        }
        HotkeyAction::EmitEditorShortcutAddMarker => {
            let _ = app.emit_to(EDITOR_MAIN_LABEL, EVENT_EDITOR_ADD_MARKER, ());
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle_island_ctx() -> HotkeyContext {
        HotkeyContext {
            phase: RecorderPhase::Idle,
            island_visible: true,
            showing_done_card: false,
            editor_active: false,
            export_in_progress: false,
        }
    }

    #[test]
    fn toggle_rec_starts_only_when_island_ready_and_not_blocked() {
        assert_eq!(evaluate_toggle_rec(idle_island_ctx()), HotkeyAction::StartRecording);
        assert_eq!(
            evaluate_toggle_rec(HotkeyContext {
                island_visible: false,
                ..idle_island_ctx()
            }),
            HotkeyAction::Ignore
        );
        assert_eq!(
            evaluate_toggle_rec(HotkeyContext {
                showing_done_card: true,
                ..idle_island_ctx()
            }),
            HotkeyAction::Ignore
        );
        assert_eq!(
            evaluate_toggle_rec(HotkeyContext {
                editor_active: true,
                ..idle_island_ctx()
            }),
            HotkeyAction::Ignore
        );
        assert_eq!(
            evaluate_toggle_rec(HotkeyContext {
                export_in_progress: true,
                ..idle_island_ctx()
            }),
            HotkeyAction::Ignore
        );
        assert_eq!(
            evaluate_toggle_rec(HotkeyContext {
                phase: RecorderPhase::Countdown,
                ..idle_island_ctx()
            }),
            HotkeyAction::Ignore
        );
    }

    #[test]
    fn toggle_rec_stops_when_recording_or_paused_unless_exporting() {
        for phase in [RecorderPhase::Recording, RecorderPhase::Paused] {
            assert_eq!(
                evaluate_toggle_rec(HotkeyContext {
                    phase,
                    island_visible: false,
                    ..idle_island_ctx()
                }),
                HotkeyAction::StopRecording
            );
            assert_eq!(
                evaluate_toggle_rec(HotkeyContext {
                    phase,
                    export_in_progress: true,
                    ..idle_island_ctx()
                }),
                HotkeyAction::Ignore
            );
        }
    }

    #[test]
    fn live_marker_routes_by_phase_and_editor_focus() {
        assert_eq!(
            evaluate_live_marker(HotkeyContext {
                phase: RecorderPhase::Recording,
                ..idle_island_ctx()
            }),
            HotkeyAction::AddLiveMarker
        );
        assert_eq!(
            evaluate_live_marker(HotkeyContext {
                phase: RecorderPhase::Idle,
                editor_active: true,
                ..idle_island_ctx()
            }),
            HotkeyAction::EmitEditorShortcutAddMarker
        );
        assert_eq!(evaluate_live_marker(idle_island_ctx()), HotkeyAction::Ignore);
        assert_eq!(
            evaluate_live_marker(HotkeyContext {
                phase: RecorderPhase::Paused,
                editor_active: true,
                ..idle_island_ctx()
            }),
            HotkeyAction::Ignore
        );
    }
}

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WebviewWindow};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowDisplayAffinity, SetWindowDisplayAffinity, WINDOW_DISPLAY_AFFINITY,
};

pub const RECORDER_ISLAND_LABEL: &str = "recorder-island";
pub const REGION_SELECTOR_LABEL: &str = "region-selector";
pub const WDA_EXCLUDEFROMCAPTURE_RAW: u32 = 0x0000_0011;

pub const TRAY_ID: &str = "xstudio-stealth-fallback";
const MENU_STOP_RECORDING_ID: &str = "stop-recording";
const MENU_TOGGLE_ISLAND_ID: &str = "toggle-recorder-island";
const MENU_QUIT_ID: &str = "quit-app";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StealthRecordingAction {
    KeepFloatingVisible,
    HideFloatingAndUseTray,
}

/// 依据隐身回读校验结果与当前录制阶段决定是否必须隐藏悬浮窗并启用托盘兜底。
pub fn evaluate_stealth_recording_policy(
    stealth: StealthState,
    entering_recording: bool,
) -> StealthRecordingAction {
    if entering_recording && !stealth.is_all_verified() {
        StealthRecordingAction::HideFloatingAndUseTray
    } else {
        StealthRecordingAction::KeepFloatingVisible
    }
}

/// 判定系统托盘“停止录制”菜单项在当前阶段是否应触发安全停录。
pub fn should_tray_stop_recording(phase: crate::clock::RecorderPhase) -> bool {
    matches!(
        phase,
        crate::clock::RecorderPhase::Recording | crate::clock::RecorderPhase::Paused
    )
}

/// 记录悬浮窗口在启动阶段的防录制隐身回读校验结果（`stealth_verified`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StealthState {
    pub recorder_island_verified: bool,
    pub region_selector_verified: bool,
}

impl StealthState {
    pub fn new(recorder_island_verified: bool, region_selector_verified: bool) -> Self {
        Self {
            recorder_island_verified,
            region_selector_verified,
        }
    }

    pub fn is_all_verified(&self) -> bool {
        self.recorder_island_verified && self.region_selector_verified
    }
}

/// 为指定顶层窗口设置 `WDA_EXCLUDEFROMCAPTURE` 并立即回读核实结果等于 `0x00000011`。
pub fn apply_and_verify_exclude_from_capture(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }

    // SAFETY: 已在上方排除空指针；正常调用路径中 hwnd 来自 Tauri 已创建的有效顶层窗口句柄，
    // 且在首次 show() 前执行。readback 为本函数栈上可变局部 u32，生命周期覆盖整次调用。
    unsafe {
        if SetWindowDisplayAffinity(hwnd, WINDOW_DISPLAY_AFFINITY(WDA_EXCLUDEFROMCAPTURE_RAW))
            .is_err()
        {
            return false;
        }
        let mut readback: u32 = 0;
        if GetWindowDisplayAffinity(hwnd, &mut readback).is_err() {
            return false;
        }
        readback == WDA_EXCLUDEFROMCAPTURE_RAW
    }
}

/// 获取 `WebviewWindow` 的原生 HWND 并执行隐身设置与回读校验，任一步失败返回 `false`。
pub fn apply_window_stealth(window: &WebviewWindow) -> bool {
    match window.hwnd() {
        Ok(raw_hwnd) => apply_and_verify_exclude_from_capture(HWND(raw_hwnd.0)),
        Err(_) => false,
    }
}

/// 统一通过 Tauri 2 内置接口切换鼠标穿透，避免手写 `GWL_EXSTYLE` 破坏 WebView2 透明合成层。
#[allow(dead_code)] // 供后续 P1-T1 录制态切换调用
pub fn apply_cursor_passthrough(
    window: &WebviewWindow,
    ignore: bool,
) -> Result<(), tauri::Error> {
    window.set_ignore_cursor_events(ignore)
}

/// 当任意悬浮窗口未通过隐身回读校验时，立即隐藏全部悬浮窗口以避免暴露于录制画面。
pub fn hide_floating_windows_if_unverified(app: &AppHandle, state: &StealthState) {
    if state.is_all_verified() {
        return;
    }

    for label in [RECORDER_ISLAND_LABEL, REGION_SELECTOR_LABEL] {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.hide();
        }
    }
}

/// 初始化系统托盘图标（左键唤出窗口，右键提供停止录制、显示/隐藏控制条与退出）。
/// 若托盘已创建则幂等返回 `Ok(())`。
pub fn init_app_tray(app: &AppHandle, stealth_verified: bool) -> Result<(), tauri::Error> {
    if app.tray_by_id(TRAY_ID).is_some() {
        return Ok(());
    }

    let stop_item = MenuItem::with_id(
        app,
        MENU_STOP_RECORDING_ID,
        "停止录制 (Ctrl+Alt+R)",
        true,
        None::<&str>,
    )?;
    let toggle_item =
        MenuItem::with_id(app, MENU_TOGGLE_ISLAND_ID, "显示/隐藏控制条", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT_ID, "退出 KinoCap", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&stop_item, &toggle_item, &quit_item])?;

    let tooltip = if stealth_verified {
        "KinoCap"
    } else {
        "KinoCap（防录制隐身已降级至托盘）"
    };

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(tooltip)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app_handle = tray.app_handle();
                if let Some(editor) = app_handle.get_webview_window("editor-main") {
                    if editor.is_visible().unwrap_or(false) {
                        let _ = editor.unminimize();
                        let _ = editor.show();
                        let _ = editor.set_focus();
                        return;
                    }
                }
                if let Some(window) = app_handle.get_webview_window(RECORDER_ISLAND_LABEL) {
                    let _ = window.unminimize();
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
        })
        .on_menu_event(|app_handle, event| match event.id().as_ref() {
            MENU_STOP_RECORDING_ID => {
                if let Some(manager) =
                    app_handle.try_state::<crate::commands::capture_cmd::RecordingManager>()
                {
                    if should_tray_stop_recording(manager.clock().phase()) {
                        let manager_clone = manager.inner().clone();
                        let app_clone = app_handle.clone();
                        let _ = std::thread::Builder::new()
                            .name("xstudio-tray-stop".into())
                            .spawn(move || {
                                let _ = manager_clone.finish_recording(
                                    &app_clone,
                                    crate::project::schema::StopTrigger::Hotkey,
                                );
                            });
                    }
                }
            }
            MENU_TOGGLE_ISLAND_ID => {
                if let Some(window) = app_handle.get_webview_window(RECORDER_ISLAND_LABEL) {
                    if window.is_visible().unwrap_or(false) {
                        let _ = window.hide();
                    } else {
                        let _ = window.unminimize();
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
            }
            MENU_QUIT_ID => {
                app_handle.exit(0);
            }
            _ => {}
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.build(app)?;
    Ok(())
}

/// 仅在隐身回读校验失败时创建最小系统托盘降级入口（停止录制、显示/隐藏控制条与退出）。
/// 若托盘已创建则幂等返回 `Ok(())`。
pub fn init_fallback_tray(app: &AppHandle) -> Result<(), tauri::Error> {
    init_app_tray(app, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wda_exclude_from_capture_constant_matches_spec() {
        assert_eq!(WDA_EXCLUDEFROMCAPTURE_RAW, 0x0000_0011);
    }

    #[test]
    fn stealth_state_is_all_verified_matrix() {
        assert!(StealthState::new(true, true).is_all_verified());
        assert!(!StealthState::new(true, false).is_all_verified());
        assert!(!StealthState::new(false, true).is_all_verified());
        assert!(!StealthState::new(false, false).is_all_verified());
        assert!(!StealthState::default().is_all_verified());
    }

    #[test]
    fn apply_and_verify_returns_false_for_null_hwnd() {
        assert!(!apply_and_verify_exclude_from_capture(HWND(std::ptr::null_mut())));
    }

    #[test]
    fn stealth_unverified_policy_hides_floating_and_allows_tray_stop_during_recording() {
        use crate::clock::RecorderPhase;

        assert_eq!(
            evaluate_stealth_recording_policy(StealthState::new(false, true), true),
            StealthRecordingAction::HideFloatingAndUseTray
        );
        assert_eq!(
            evaluate_stealth_recording_policy(StealthState::new(true, false), true),
            StealthRecordingAction::HideFloatingAndUseTray
        );
        assert_eq!(
            evaluate_stealth_recording_policy(StealthState::new(true, true), true),
            StealthRecordingAction::KeepFloatingVisible
        );
        assert_eq!(
            evaluate_stealth_recording_policy(StealthState::new(false, false), false),
            StealthRecordingAction::KeepFloatingVisible
        );

        assert!(should_tray_stop_recording(RecorderPhase::Recording));
        assert!(should_tray_stop_recording(RecorderPhase::Paused));
        assert!(!should_tray_stop_recording(RecorderPhase::Idle));
        assert!(!should_tray_stop_recording(RecorderPhase::Countdown));
        assert!(!should_tray_stop_recording(RecorderPhase::Stopped));
    }
}

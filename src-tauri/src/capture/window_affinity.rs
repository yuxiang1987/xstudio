use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, WebviewWindow};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowDisplayAffinity, SetWindowDisplayAffinity, WINDOW_DISPLAY_AFFINITY,
};

pub const RECORDER_ISLAND_LABEL: &str = "recorder-island";
pub const REGION_SELECTOR_LABEL: &str = "region-selector";
pub const WDA_EXCLUDEFROMCAPTURE_RAW: u32 = 0x0000_0011;

const TRAY_ID: &str = "xstudio-stealth-fallback";
const MENU_TOGGLE_ISLAND_ID: &str = "toggle-recorder-island";
const MENU_QUIT_ID: &str = "quit-app";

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

/// 仅在隐身回读校验失败时创建最小系统托盘降级入口（显示/隐藏控制条与退出）。
pub fn init_fallback_tray(app: &AppHandle) -> Result<(), tauri::Error> {
    let toggle_item =
        MenuItem::with_id(app, MENU_TOGGLE_ISLAND_ID, "显示/隐藏控制条", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT_ID, "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&toggle_item, &quit_item])?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("XStudio（防录制隐身已降级至托盘）")
        .menu(&menu)
        .on_menu_event(|app_handle, event| match event.id().as_ref() {
            MENU_TOGGLE_ISLAND_ID => {
                if let Some(window) = app_handle.get_webview_window(RECORDER_ISLAND_LABEL) {
                    if window.is_visible().unwrap_or(false) {
                        let _ = window.hide();
                    } else {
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
}

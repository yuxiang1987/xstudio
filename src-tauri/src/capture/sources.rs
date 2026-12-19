use std::ffi::c_void;
use std::mem::size_of;

use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HDC, HMONITOR, MONITORINFOEXW,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetCursorPos, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, GWL_EXSTYLE,
    MONITORINFOF_PRIMARY, WS_EX_TOOLWINDOW,
};

use crate::commands::capture_cmd::{DisplayInfo, PhysicalRect, WindowInfo};

pub const MIN_CAPTURE_WIDTH: u32 = 160;
pub const MIN_CAPTURE_HEIGHT: u32 = 120;

struct MonitorEntry {
    handle: isize,
    info: DisplayInfo,
}

fn rect_to_physical(rect: RECT) -> PhysicalRect {
    PhysicalRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

fn wide_buf_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _lprect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    if lparam.0 == 0 {
        return BOOL(0);
    }
    let entries = &mut *(lparam.0 as *mut Vec<MonitorEntry>);
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if !GetMonitorInfoW(hmonitor, &mut mi.monitorInfo as *mut _).as_bool() {
        return BOOL(1);
    }

    let raw_id = wide_buf_to_string(&mi.szDevice);
    let monitor_id = if raw_id.is_empty() {
        format!("DISPLAY{}", entries.len() + 1)
    } else {
        raw_id
    };
    let name = format!("显示器 {}", entries.len() + 1);
    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    let dpi_scale =
        if GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
            && dpi_x > 0
        {
            dpi_x as f64 / 96.0
        } else {
            1.0
        };
    let is_primary = (mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;

    entries.push(MonitorEntry {
        handle: hmonitor.0 as isize,
        info: DisplayInfo {
            monitor_id,
            name,
            rc_monitor: rect_to_physical(mi.monitorInfo.rcMonitor),
            dpi_scale,
            is_primary,
        },
    });
    BOOL(1)
}

fn enumerate_monitor_entries() -> Vec<MonitorEntry> {
    let mut entries: Vec<MonitorEntry> = Vec::new();
    // SAFETY: entries 为当前栈上可变 Vec，回调仅在 EnumDisplayMonitors 同步执行期间借用其指针。
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_proc),
            LPARAM(&mut entries as *mut Vec<MonitorEntry> as isize),
        );
    }
    entries
}

pub fn list_displays() -> Vec<DisplayInfo> {
    enumerate_monitor_entries()
        .into_iter()
        .map(|entry| entry.info)
        .collect()
}

pub fn find_monitor_handle(monitor_id: &str) -> Option<(isize, PhysicalRect)> {
    enumerate_monitor_entries()
        .into_iter()
        .find(|entry| entry.info.monitor_id == monitor_id)
        .map(|entry| (entry.handle, entry.info.rc_monitor))
}

pub fn find_monitor_info(monitor_id: &str) -> Option<(isize, DisplayInfo)> {
    enumerate_monitor_entries()
        .into_iter()
        .find(|entry| entry.info.monitor_id == monitor_id)
        .map(|entry| (entry.handle, entry.info))
}

/// 为 `region-selector` 解析单个目标物理显示器：
/// 优先匹配 `monitor_id`；为 `None` 时选取当前鼠标所在显示器，否则回退主屏或首个显示器。
pub fn find_monitor_for_selector(monitor_id: Option<&str>) -> Option<DisplayInfo> {
    let entries = enumerate_monitor_entries();
    if let Some(id) = monitor_id {
        if !id.is_empty() {
            return entries
                .into_iter()
                .find(|entry| entry.info.monitor_id == id)
                .map(|entry| entry.info);
        }
    }
    let mut pt = POINT::default();
    // SAFETY: pt 为栈上有效 POINT 结构体。
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        if let Some(entry) = entries.iter().find(|entry| {
            let r = entry.info.rc_monitor;
            pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
        }) {
            return Some(entry.info.clone());
        }
    }
    entries
        .iter()
        .find(|entry| entry.info.is_primary)
        .or_else(|| entries.first())
        .map(|entry| entry.info.clone())
}

/// 根据目标窗口句柄解析其所属的单个物理显示器与真实物理边界矩形（过滤无效/最小化窗口）。
pub fn find_monitor_for_window(hwnd: u64) -> Option<(DisplayInfo, PhysicalRect)> {
    if !is_window_valid(hwnd) || is_window_minimized(hwnd) {
        return None;
    }
    let win_rect = get_window_physical_rect(hwnd)?;
    let entries = enumerate_monitor_entries();
    if entries.is_empty() {
        return None;
    }
    // SAFETY: 已在上方校验 is_window_valid(hwnd)。
    let hmon = unsafe { MonitorFromWindow(u64_to_hwnd(hwnd), MONITOR_DEFAULTTONEAREST) };
    let target_handle = hmon.0 as isize;
    if let Some(entry) = entries.iter().find(|entry| entry.handle == target_handle) {
        return Some((entry.info.clone(), win_rect));
    }

    // 回退：按窗口与显示器的最大物理交集面积匹配单屏
    entries
        .into_iter()
        .max_by_key(|entry| {
            let r = entry.info.rc_monitor;
            let iw = (win_rect.right.min(r.right) as i64 - win_rect.left.max(r.left) as i64).max(0);
            let ih = (win_rect.bottom.min(r.bottom) as i64 - win_rect.top.max(r.top) as i64).max(0);
            iw * ih
        })
        .map(|entry| (entry.info, win_rect))
}

#[allow(dead_code)] // 供 P1-T2 与 P3-T1 复用
pub fn find_display_rect(monitor_id: &str) -> Option<PhysicalRect> {
    find_monitor_handle(monitor_id).map(|(_, rect)| rect)
}

fn u64_to_hwnd(hwnd: u64) -> HWND {
    HWND(hwnd as usize as *mut c_void)
}

pub fn is_window_valid(hwnd: u64) -> bool {
    if hwnd == 0 {
        return false;
    }
    // SAFETY: 仅查询句柄有效性，不解引用内存。
    unsafe { IsWindow(Some(u64_to_hwnd(hwnd))).as_bool() }
}

pub fn is_window_minimized(hwnd: u64) -> bool {
    if hwnd == 0 {
        return false;
    }
    // SAFETY: 仅查询句柄最小化状态。
    unsafe { IsIconic(u64_to_hwnd(hwnd)).as_bool() }
}

pub fn get_window_physical_rect(hwnd: u64) -> Option<PhysicalRect> {
    if hwnd == 0 {
        return None;
    }
    let mut rect = RECT::default();
    // SAFETY: rect 为栈上有效 RECT，大小与 DWMWA_EXTENDED_FRAME_BOUNDS 要求一致。
    let hr = unsafe {
        DwmGetWindowAttribute(
            u64_to_hwnd(hwnd),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    };
    if hr.is_ok() {
        Some(rect_to_physical(rect))
    } else {
        None
    }
}

pub fn get_window_title(hwnd: u64) -> Option<String> {
    if hwnd == 0 {
        return None;
    }
    let native = u64_to_hwnd(hwnd);
    // SAFETY: GetWindowTextLengthW 与 GetWindowTextW 接收有效缓冲区及包含 NUL 终止符的长度。
    unsafe {
        let len = GetWindowTextLengthW(native);
        if len <= 0 {
            return None;
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = GetWindowTextW(native, &mut buf);
        if copied <= 0 {
            return None;
        }
        let title = String::from_utf16_lossy(&buf[..copied as usize])
            .trim()
            .to_string();
        if title.is_empty() {
            None
        } else {
            Some(title)
        }
    }
}

struct WindowEnumCtx {
    current_pid: u32,
    windows: Vec<WindowInfo>,
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if lparam.0 == 0 || hwnd.0.is_null() {
        return BOOL(1);
    }
    let ctx = &mut *(lparam.0 as *mut WindowEnumCtx);
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return BOOL(1);
    }

    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return BOOL(1);
    }

    let mut pid: u32 = 0;
    let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == ctx.current_pid {
        return BOOL(1);
    }

    let raw_hwnd = hwnd.0 as usize as u64;
    let Some(title) = get_window_title(raw_hwnd) else {
        return BOOL(1);
    };
    let Some(rect) = get_window_physical_rect(raw_hwnd) else {
        return BOOL(1);
    };

    let width = rect.right.saturating_sub(rect.left);
    let height = rect.bottom.saturating_sub(rect.top);
    if width < MIN_CAPTURE_WIDTH as i32 || height < MIN_CAPTURE_HEIGHT as i32 {
        return BOOL(1);
    }

    ctx.windows.push(WindowInfo {
        hwnd: raw_hwnd,
        title,
        width: width as u32,
        height: height as u32,
    });
    BOOL(1)
}

pub fn list_windows() -> Vec<WindowInfo> {
    let mut ctx = WindowEnumCtx {
        current_pid: std::process::id(),
        windows: Vec::new(),
    };
    // SAFETY: ctx 为栈上结构体，回调仅在 EnumWindows 同步执行期间访问。
    unsafe {
        let _ = EnumWindows(
            Some(enum_window_proc),
            LPARAM(&mut ctx as *mut WindowEnumCtx as isize),
        );
    }
    ctx.windows
}

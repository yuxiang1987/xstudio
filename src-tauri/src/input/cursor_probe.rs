use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::RecvTimeoutError;
use parking_lot::RwLock;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorInfo, GetCursorPos, LoadCursorW, CURSORINFO, CURSOR_SHOWING, IDC_APPSTARTING,
    IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_WAIT, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

use crate::capture::dpi::normalize_physical_point;
use crate::clock::RecordingClock;
use crate::commands::capture_cmd::PhysicalRect;
use crate::input::mouse_hook::{drain_raw_events, raw_receiver};
use crate::project::schema::{CursorKind, NormalizedPoint, PointerEventKind, PointerEventRecord};

const MOVE_THIN_INTERVAL_NS: u64 = 4_000_000; // 4ms
const PROBE_POLL_INTERVAL: Duration = Duration::from_millis(8); // ~120Hz
const UIPI_POLL_INTERVAL: Duration = Duration::from_millis(16); // UIPI 盲区补采与光标形态采样间隔
const NS_PER_SEC: f64 = 1_000_000_000.0;

/// 标准系统光标句柄表，用于将 `GetCursorInfo` 返回的 `hCursor` 收敛映射为 6 类 `CursorKind`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SystemCursorHandles {
    pub arrow: isize,
    pub ibeam: isize,
    pub hand: isize,
    pub crosshair: isize,
    pub wait: isize,
    pub app_starting: isize,
}

impl SystemCursorHandles {
    pub fn load_system() -> Self {
        let load = |id| {
            // SAFETY: LoadCursorW(None, IDC_*) 加载共享系统预定义光标句柄，无需销毁。
            unsafe { LoadCursorW(None, id) }
                .map(|h| h.0 as isize)
                .unwrap_or(0)
        };
        Self {
            arrow: load(IDC_ARROW),
            ibeam: load(IDC_IBEAM),
            hand: load(IDC_HAND),
            crosshair: load(IDC_CROSS),
            wait: load(IDC_WAIT),
            app_starting: load(IDC_APPSTARTING),
        }
    }

    pub fn map_hcursor(&self, hcursor: isize) -> CursorKind {
        if hcursor == 0 {
            return CursorKind::Other;
        }
        if hcursor == self.arrow {
            CursorKind::Arrow
        } else if hcursor == self.ibeam {
            CursorKind::Ibeam
        } else if hcursor == self.hand {
            CursorKind::Hand
        } else if hcursor == self.crosshair {
            CursorKind::Crosshair
        } else if hcursor == self.wait || hcursor == self.app_starting {
            CursorKind::Wait
        } else {
            CursorKind::Other
        }
    }
}

fn query_cursor_kind(handles: &SystemCursorHandles) -> Option<CursorKind> {
    let mut ci = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: ci 为栈上有效 CURSORINFO 且已正确填充 cbSize。
    if unsafe { GetCursorInfo(&mut ci) }.is_ok() && (ci.flags.0 & CURSOR_SHOWING.0) != 0 {
        Some(handles.map_hcursor(ci.hCursor.0 as isize))
    } else {
        None
    }
}

/// 纯逻辑光标轨迹处理器（抽稀、按键 100% 保留、录制岛点击过滤、未钳制归一化）。
#[derive(Debug, Clone)]
pub struct CursorProcessor {
    source_rect: PhysicalRect,
    last_move_pts_ns: Option<u64>,
    last_move_pos: Option<(i32, i32)>,
    seeded: bool,
}

impl CursorProcessor {
    pub fn new(source_rect: PhysicalRect) -> Self {
        Self {
            source_rect,
            last_move_pts_ns: None,
            last_move_pos: None,
            seeded: false,
        }
    }

    pub fn map_win32_msg(msg: u32) -> Option<PointerEventKind> {
        match msg {
            WM_MOUSEMOVE => Some(PointerEventKind::Move),
            WM_LBUTTONDOWN => Some(PointerEventKind::LeftClick),
            WM_RBUTTONDOWN => Some(PointerEventKind::RightClick),
            WM_LBUTTONUP => Some(PointerEventKind::LeftUp),
            WM_RBUTTONUP => Some(PointerEventKind::RightUp),
            _ => None,
        }
    }

    pub fn normalize(&self, x: i32, y: i32) -> (NormalizedPoint, bool) {
        normalize_physical_point(self.source_rect, x, y)
    }

    fn is_button_event(kind: PointerEventKind) -> bool {
        !matches!(kind, PointerEventKind::Move)
    }

    fn point_in_rect(x: i32, y: i32, rect: PhysicalRect) -> bool {
        x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
    }

    pub fn process_event(
        &mut self,
        x: i32,
        y: i32,
        kind: PointerEventKind,
        pts_ns: u64,
        island_phys_rect: Option<PhysicalRect>,
        cursor_kind: Option<CursorKind>,
    ) -> Option<PointerEventRecord> {
        if let Some(rect) = island_phys_rect {
            if Self::is_button_event(kind) && Self::point_in_rect(x, y, rect) {
                return None;
            }
        }

        if kind == PointerEventKind::Move {
            if let (Some(last_ns), Some((lx, ly))) = (self.last_move_pts_ns, self.last_move_pos) {
                let dt_ok = pts_ns.saturating_sub(last_ns) >= MOVE_THIN_INTERVAL_NS;
                let dist_ok = x != lx || y != ly;
                if !dt_ok && !dist_ok {
                    return None;
                }
            }
            self.last_move_pts_ns = Some(pts_ns);
            self.last_move_pos = Some((x, y));
        }

        let (location, in_bounds) = self.normalize(x, y);
        Some(PointerEventRecord {
            time: pts_ns as f64 / NS_PER_SEC,
            location,
            in_bounds,
            kind,
            cursor_kind,
        })
    }

    /// UIPI 16ms 轮询补采：仅当物理坐标相比上一次采样点发生变化时补入一条 `move` 事件，避免静止刷屏。
    pub fn process_uipi_poll(
        &mut self,
        x: i32,
        y: i32,
        pts_ns: u64,
        cursor_kind: Option<CursorKind>,
    ) -> Option<PointerEventRecord> {
        if self.last_move_pos == Some((x, y)) {
            return None;
        }
        self.last_move_pts_ns = Some(pts_ns);
        self.last_move_pos = Some((x, y));
        let (location, in_bounds) = self.normalize(x, y);
        Some(PointerEventRecord {
            time: pts_ns as f64 / NS_PER_SEC,
            location,
            in_bounds,
            kind: PointerEventKind::Move,
            cursor_kind,
        })
    }

    /// 首帧锚定 `t = 0.0` 时生成一条起始 `move` 种子点。
    pub fn create_seed_event(
        &mut self,
        x: i32,
        y: i32,
        cursor_kind: Option<CursorKind>,
    ) -> Option<PointerEventRecord> {
        if self.seeded {
            return None;
        }
        self.seeded = true;
        self.last_move_pts_ns = Some(0);
        self.last_move_pos = Some((x, y));
        let (location, in_bounds) = self.normalize(x, y);
        Some(PointerEventRecord {
            time: 0.0,
            location,
            in_bounds,
            kind: PointerEventKind::Move,
            cursor_kind,
        })
    }
}

#[derive(Debug, Default)]
pub struct CursorProbeResult {
    pub events: Vec<PointerEventRecord>,
    pub click_count: u64,
}

/// 120Hz 光标事件消费线程句柄。
pub struct CursorProbeHandle {
    stop_flag: Arc<AtomicBool>,
    thread: Option<JoinHandle<CursorProbeResult>>,
}

impl CursorProbeHandle {
    pub fn start(
        source_rect: PhysicalRect,
        clock: Arc<RecordingClock>,
        island_phys_rect: Arc<RwLock<Option<PhysicalRect>>>,
    ) -> Self {
        drain_raw_events();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_flag_clone = stop_flag.clone();

        let thread = thread::Builder::new()
            .name("xstudio-cursor-probe".into())
            .spawn(move || {
                let rx = raw_receiver();
                let cursor_handles = SystemCursorHandles::load_system();
                let mut processor = CursorProcessor::new(source_rect);
                let mut result = CursorProbeResult::default();
                let mut seed_attempted = false;
                let mut last_hook_at = Instant::now();
                let mut last_uipi_poll_at = Instant::now();
                let mut last_cursor_query_at: Option<Instant> = None;
                let mut cached_cursor_kind: Option<CursorKind> = None;

                let mut sample_cursor_kind = |now: Instant, force: bool| -> Option<CursorKind> {
                    let due = last_cursor_query_at
                        .is_none_or(|prev| now.saturating_duration_since(prev) >= UIPI_POLL_INTERVAL);
                    if force || due {
                        cached_cursor_kind = query_cursor_kind(&cursor_handles);
                        last_cursor_query_at = Some(now);
                    }
                    cached_cursor_kind
                };

                while !stop_flag_clone.load(Ordering::Acquire) {
                    if !seed_attempted && clock.is_anchored() {
                        seed_attempted = true;
                        let mut pt = POINT::default();
                        // SAFETY: pt 为栈上有效 POINT 结构体。
                        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                            let ck = sample_cursor_kind(Instant::now(), true);
                            if let Some(rec) = processor.create_seed_event(pt.x, pt.y, ck) {
                                result.events.push(rec);
                            }
                        }
                    }
                    match rx.recv_timeout(PROBE_POLL_INTERVAL) {
                        Ok(ev) => {
                            last_hook_at = Instant::now();
                            if !seed_attempted && clock.is_anchored() {
                                seed_attempted = true;
                                let mut pt = POINT::default();
                                if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                                    let ck = sample_cursor_kind(Instant::now(), true);
                                    if let Some(rec) = processor.create_seed_event(pt.x, pt.y, ck) {
                                        result.events.push(rec);
                                    }
                                }
                            }
                            let Some(kind) = CursorProcessor::map_win32_msg(ev.msg) else {
                                continue;
                            };
                            let Some(pts_ns) = clock.sample_pts_ns(ev.instant) else {
                                continue;
                            };
                            let is_button = CursorProcessor::is_button_event(kind);
                            let ck = sample_cursor_kind(ev.instant, is_button);
                            let island = *island_phys_rect.read();
                            if let Some(rec) =
                                processor.process_event(ev.x, ev.y, kind, pts_ns, island, ck)
                            {
                                if matches!(
                                    rec.kind,
                                    PointerEventKind::LeftClick | PointerEventKind::RightClick
                                ) {
                                    result.click_count += 1;
                                }
                                result.events.push(rec);
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {
                            let now = Instant::now();
                            if last_hook_at.elapsed() >= UIPI_POLL_INTERVAL
                                && now.saturating_duration_since(last_uipi_poll_at)
                                    >= UIPI_POLL_INTERVAL
                            {
                                if let Some(pts_ns) = clock.sample_pts_ns(now) {
                                    last_uipi_poll_at = now;
                                    let mut pt = POINT::default();
                                    // SAFETY: pt 为栈上有效 POINT 结构体。
                                    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                                        let ck = sample_cursor_kind(now, true);
                                        if let Some(rec) =
                                            processor.process_uipi_poll(pt.x, pt.y, pts_ns, ck)
                                        {
                                            result.events.push(rec);
                                        }
                                    }
                                }
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                result
            })
            .ok();

        Self { stop_flag, thread }
    }

    pub fn stop(mut self) -> CursorProbeResult {
        self.stop_flag.store(true, Ordering::Release);
        self.thread
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default()
    }
}

impl Drop for CursorProbeHandle {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_1080p() -> PhysicalRect {
        PhysicalRect {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 500,
        }
    }

    #[test]
    fn move_thinning_keeps_4ms_or_1px_delta_and_buttons_always_kept() {
        let mut p = CursorProcessor::new(rect_1080p());
        assert!(p
            .process_event(100, 100, PointerEventKind::Move, 0, None, Some(CursorKind::Arrow))
            .is_some());
        // <4ms 且位移 0px：丢弃
        assert!(p
            .process_event(100, 100, PointerEventKind::Move, 3_999_999, None, None)
            .is_none());
        // >=4ms 且位移 0px：保留
        assert!(p
            .process_event(100, 100, PointerEventKind::Move, 4_000_000, None, None)
            .is_some());
        // <4ms 且位移 1px：保留
        assert!(p
            .process_event(101, 100, PointerEventKind::Move, 4_500_000, None, None)
            .is_some());

        // 四类按键 100% 保留，不受抽稀影响
        for kind in [
            PointerEventKind::LeftClick,
            PointerEventKind::LeftUp,
            PointerEventKind::RightClick,
            PointerEventKind::RightUp,
        ] {
            assert!(p
                .process_event(101, 100, kind, 4_500_100, None, Some(CursorKind::Hand))
                .is_some());
        }
    }

    #[test]
    fn filters_button_events_inside_island_rect_but_keeps_moves() {
        let mut p = CursorProcessor::new(rect_1080p());
        let island = Some(PhysicalRect {
            left: 400,
            top: 400,
            right: 600,
            bottom: 480,
        });
        assert!(p
            .process_event(500, 440, PointerEventKind::Move, 10_000_000, island, None)
            .is_some());
        assert!(p
            .process_event(500, 440, PointerEventKind::LeftClick, 10_000_000, island, None)
            .is_none());
        assert!(p
            .process_event(500, 440, PointerEventKind::RightUp, 10_000_000, island, None)
            .is_none());
        // 矩形边界外（right/bottom 为开区间）保留
        assert!(p
            .process_event(600, 440, PointerEventKind::LeftClick, 10_000_000, island, None)
            .is_some());
    }

    #[test]
    fn normalize_does_not_clamp_and_sets_in_bounds() {
        let p = CursorProcessor::new(PhysicalRect {
            left: 100,
            top: 50,
            right: 1100,
            bottom: 550,
        });
        let (pt_in, in_b) = p.normalize(600, 300);
        assert!(in_b);
        assert!((pt_in.x - 0.5).abs() < 1e-9);
        assert!((pt_in.y - 0.5).abs() < 1e-9);

        let (pt_out, out_b) = p.normalize(1600, -50);
        assert!(!out_b);
        assert!((pt_out.x - 1.5).abs() < 1e-9);
        assert!((pt_out.y - (-0.2)).abs() < 1e-9);
    }

    #[test]
    fn create_seed_event_emits_once_at_zero() {
        let mut p = CursorProcessor::new(rect_1080p());
        let seed = p.create_seed_event(250, 125, Some(CursorKind::Arrow)).unwrap();
        assert_eq!(seed.time, 0.0);
        assert_eq!(seed.kind, PointerEventKind::Move);
        assert_eq!(seed.cursor_kind, Some(CursorKind::Arrow));
        assert!(seed.in_bounds);
        assert!(p.create_seed_event(250, 125, None).is_none());
    }

    #[test]
    fn uipi_poll_emits_only_when_position_changes_and_preserves_unclamped() {
        let mut p = CursorProcessor::new(rect_1080p());
        assert!(p
            .create_seed_event(100, 100, Some(CursorKind::Arrow))
            .is_some());
        // 静止不补采
        assert!(p
            .process_uipi_poll(100, 100, 16_000_000, Some(CursorKind::Ibeam))
            .is_none());
        // 位移且越界：补采且不钳制
        let rec = p
            .process_uipi_poll(1200, -50, 32_000_000, Some(CursorKind::Ibeam))
            .unwrap();
        assert_eq!(rec.kind, PointerEventKind::Move);
        assert_eq!(rec.cursor_kind, Some(CursorKind::Ibeam));
        assert!(!rec.in_bounds);
        assert!((rec.location.x - 1.2).abs() < 1e-9);
        assert!((rec.location.y - (-0.1)).abs() < 1e-9);
        // 再次静止不补采
        assert!(p
            .process_uipi_poll(1200, -50, 48_000_000, Some(CursorKind::Ibeam))
            .is_none());
    }

    #[test]
    fn negative_origin_monitor_cursor_events_and_uipi_poll_stay_accurate() {
        // 左侧负坐标副屏选区 (-2410, -900) -> (-910, 0)（1500x900）
        let mut p = CursorProcessor::new(PhysicalRect {
            left: -2410,
            top: -900,
            right: -910,
            bottom: 0,
        });
        let seed = p.create_seed_event(-1660, -450, Some(CursorKind::Arrow)).unwrap();
        assert!(seed.in_bounds);
        assert!((seed.location.x - 0.5).abs() < 1e-12);
        assert!((seed.location.y - 0.5).abs() < 1e-12);

        let click = p
            .process_event(
                -2410,
                -900,
                PointerEventKind::LeftClick,
                10_000_000,
                None,
                Some(CursorKind::Hand),
            )
            .unwrap();
        assert!(click.in_bounds);
        assert!((click.location.x - 0.0).abs() < 1e-12);
        assert!((click.location.y - 0.0).abs() < 1e-12);

        // UIPI 补采位于主屏 (590, 0) -> 相对副屏选区越界但不截断
        let poll = p
            .process_uipi_poll(590, 0, 32_000_000, Some(CursorKind::Ibeam))
            .unwrap();
        assert!(!poll.in_bounds);
        assert!((poll.location.x - 2.0).abs() < 1e-12);
        assert!((poll.location.y - 1.0).abs() < 1e-12);
    }

    #[test]
    fn system_cursor_handles_map_all_six_kinds() {
        let handles = SystemCursorHandles {
            arrow: 1,
            ibeam: 2,
            hand: 3,
            crosshair: 4,
            wait: 5,
            app_starting: 6,
        };
        assert_eq!(handles.map_hcursor(1), CursorKind::Arrow);
        assert_eq!(handles.map_hcursor(2), CursorKind::Ibeam);
        assert_eq!(handles.map_hcursor(3), CursorKind::Hand);
        assert_eq!(handles.map_hcursor(4), CursorKind::Crosshair);
        assert_eq!(handles.map_hcursor(5), CursorKind::Wait);
        assert_eq!(handles.map_hcursor(6), CursorKind::Wait);
        assert_eq!(handles.map_hcursor(999), CursorKind::Other);
        assert_eq!(handles.map_hcursor(0), CursorKind::Other);
    }
}

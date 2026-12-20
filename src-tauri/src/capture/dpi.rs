use windows::Win32::Foundation::HWND;
use windows::Win32::UI::HiDpi::GetDpiForWindow;

use crate::capture::sources::{MIN_CAPTURE_HEIGHT, MIN_CAPTURE_WIDTH};
use crate::capture::wgc_session::CropRect;
use crate::commands::capture_cmd::PhysicalRect;
use crate::commands::error::{AppError, AppErrorCode};
use crate::project::schema::NormalizedPoint;

pub const STANDARD_DPI: u32 = 96;

/// 单显示器局部逻辑矩形（相对于单屏 `region-selector` 窗口左上角，单位 CSS 逻辑像素）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 将 Win32 DPI 值（如 96/120/144/168/192）转换为缩放系数；无效 0 值回退为 `1.0`。
pub fn dpi_to_scale(dpi: u32) -> f64 {
    if dpi > 0 {
        dpi as f64 / STANDARD_DPI as f64
    } else {
        1.0
    }
}

/// 通过 `GetDpiForWindow` 查询指定窗口所在单显示器的精确缩放系数，失败或无句柄时回退至 `fallback`。
pub fn get_window_dpi_scale(hwnd: HWND, fallback: f64) -> f64 {
    if hwnd.0.is_null() {
        return fallback;
    }
    // SAFETY: hwnd 已排除空指针；正常调用路径来自 Tauri 已创建的有效顶层窗口句柄。
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi > 0 {
        dpi_to_scale(dpi)
    } else {
        fallback
    }
}

/// 将采集物理宽高统一向下取偶数并满足 `160 × 120` 最小尺寸下限（对齐 `docs/TDD.md:357-358`）。
pub fn align_even_min_dimensions(width: u32, height: u32) -> (u32, u32) {
    (
        (width & !1).max(MIN_CAPTURE_WIDTH),
        (height & !1).max(MIN_CAPTURE_HEIGHT),
    )
}

fn invalid_region_bounds(message: impl Into<String>, detail: Option<String>) -> AppError {
    AppError {
        code: AppErrorCode::InvalidRegionBounds,
        message: message.into(),
        detail,
    }
}

/// 将单显示器 `region-selector` 窗口内局部无符号逻辑坐标 `(css_x, css_y, css_w, css_h)`
/// 按单屏 `dpi_scale` 换算为目标显示器纹理内局部物理裁剪矩形（偶数向下对齐 + `160×120` 下限 + 严格不越界），
/// 并通过有符号加法生成供 `CursorProbeHandle` 使用的全局物理屏幕矩形（支持左/上负物理坐标副屏）。
pub fn compute_region_crop(
    mon_rect: PhysicalRect,
    dpi_scale: f64,
    css_x: f64,
    css_y: f64,
    css_w: f64,
    css_h: f64,
) -> Result<(CropRect, PhysicalRect), AppError> {
    if !dpi_scale.is_finite() || dpi_scale <= 0.0 {
        return Err(invalid_region_bounds(
            "显示器 DPI 缩放系数无效",
            Some(format!("dpi_scale={dpi_scale}")),
        ));
    }
    if !css_x.is_finite() || !css_y.is_finite() || !css_w.is_finite() || !css_h.is_finite() {
        return Err(invalid_region_bounds("框选区域坐标包含非法数值", None));
    }
    if css_x < 0.0 || css_y < 0.0 || css_w <= 0.0 || css_h <= 0.0 {
        return Err(invalid_region_bounds(
            "框选区域坐标必须为非负且宽高必须大于 0",
            Some(format!("x={css_x}, y={css_y}, width={css_w}, height={css_h}")),
        ));
    }

    let mon_w = ((mon_rect.right as i64) - (mon_rect.left as i64)).max(0) as u32;
    let mon_h = ((mon_rect.bottom as i64) - (mon_rect.top as i64)).max(0) as u32;

    let raw_x = (css_x * dpi_scale).round();
    let raw_y = (css_y * dpi_scale).round();
    let raw_w = (css_w * dpi_scale).round();
    let raw_h = (css_h * dpi_scale).round();

    if raw_x > u32::MAX as f64
        || raw_y > u32::MAX as f64
        || raw_w > u32::MAX as f64
        || raw_h > u32::MAX as f64
    {
        return Err(invalid_region_bounds(
            "框选区域坐标超出有效范围",
            Some(format!("raw=({raw_x},{raw_y},{raw_w},{raw_h})")),
        ));
    }

    let crop_x = raw_x as u32;
    let crop_y = raw_y as u32;
    let crop_w = raw_w as u32;
    let crop_h = raw_h as u32;

    if crop_w < MIN_CAPTURE_WIDTH || crop_h < MIN_CAPTURE_HEIGHT {
        return Err(invalid_region_bounds(
            format!("框选区域物理尺寸不得小于 {MIN_CAPTURE_WIDTH}×{MIN_CAPTURE_HEIGHT}"),
            Some(format!("crop={crop_w}x{crop_h}")),
        ));
    }

    let (aligned_w, aligned_h) = align_even_min_dimensions(crop_w, crop_h);

    if crop_x.checked_add(aligned_w).is_none_or(|r| r > mon_w)
        || crop_y.checked_add(aligned_h).is_none_or(|b| b > mon_h)
    {
        return Err(invalid_region_bounds(
            "框选区域超出目标显示器物理边界",
            Some(format!(
                "crop=({crop_x},{crop_y},{aligned_w}x{aligned_h}), mon=({mon_w}x{mon_h})"
            )),
        ));
    }

    let crop = CropRect {
        x: crop_x,
        y: crop_y,
        width: aligned_w,
        height: aligned_h,
    };

    let origin_x = (mon_rect.left as i64 + crop_x as i64)
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    let origin_y = (mon_rect.top as i64 + crop_y as i64)
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    let right = (origin_x as i64 + aligned_w as i64)
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    let bottom = (origin_y as i64 + aligned_h as i64)
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32;

    let source_rect = PhysicalRect {
        left: origin_x,
        top: origin_y,
        right,
        bottom,
    };
    Ok((crop, source_rect))
}

/// 将全局物理光标坐标 `(raw_x, raw_y)` 归一化至目标采集源物理矩形 `source_rect` 内（不钳制，保留框外轨迹）。
/// 全程使用有符号 `i64`/`f64` 差值计算，确保左/上负物理坐标副屏零截断、零偏移。
pub fn normalize_physical_point(
    source_rect: PhysicalRect,
    raw_x: i32,
    raw_y: i32,
) -> (NormalizedPoint, bool) {
    let src_w = ((source_rect.right as i64) - (source_rect.left as i64)).max(1) as f64;
    let src_h = ((source_rect.bottom as i64) - (source_rect.top as i64)).max(1) as f64;
    let nx = (raw_x as f64 - source_rect.left as f64) / src_w;
    let ny = (raw_y as f64 - source_rect.top as f64) / src_h;
    let in_bounds = (0.0..=1.0).contains(&nx) && (0.0..=1.0).contains(&ny);
    (NormalizedPoint { x: nx, y: ny }, in_bounds)
}

/// 将全局物理矩形（如单窗口 `DWMWA_EXTENDED_FRAME_BOUNDS`）裁剪到单个目标显示器 `mon_rect` 边界内，
/// 并换算为该显示器 `region-selector` 窗口内的局部逻辑矩形（用于穿透式 `CaptureViewfinder` 高亮预览）。
pub fn physical_rect_to_monitor_local_logical(
    target: PhysicalRect,
    mon_rect: PhysicalRect,
    dpi_scale: f64,
) -> Option<LogicalRect> {
    if !dpi_scale.is_finite() || dpi_scale <= 0.0 {
        return None;
    }
    let left = target.left.max(mon_rect.left);
    let top = target.top.max(mon_rect.top);
    let right = target.right.min(mon_rect.right);
    let bottom = target.bottom.min(mon_rect.bottom);
    if right <= left || bottom <= top {
        return None;
    }
    let local_x = (left as i64 - mon_rect.left as i64) as f64 / dpi_scale;
    let local_y = (top as i64 - mon_rect.top as i64) as f64 / dpi_scale;
    let local_w = (right as i64 - left as i64) as f64 / dpi_scale;
    let local_h = (bottom as i64 - top as i64) as f64 / dpi_scale;
    Some(LogicalRect {
        x: local_x,
        y: local_y,
        width: local_w,
        height: local_h,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_dpi_tiers_have_zero_rounding_drift() {
        let tiers: &[(u32, f64, f64, f64, f64, f64, u32, u32, u32, u32)] = &[
            // (dpi, expected_scale, css_x, css_y, css_w, css_h, exp_x, exp_y, exp_w, exp_h)
            (96, 1.0, 120.0, 80.0, 1280.0, 720.0, 120, 80, 1280, 720),
            (120, 1.25, 120.0, 80.0, 1024.0, 576.0, 150, 100, 1280, 720),
            (144, 1.5, 100.0, 60.0, 1280.0, 720.0, 150, 90, 1920, 1080),
            (168, 1.75, 120.0, 80.0, 800.0, 480.0, 210, 140, 1400, 840),
            (192, 2.0, 160.0, 90.0, 960.0, 540.0, 320, 180, 1920, 1080),
        ];
        let mon_4k = PhysicalRect {
            left: 0,
            top: 0,
            right: 3840,
            bottom: 2160,
        };

        for &(dpi, expected_scale, x, y, w, h, exp_x, exp_y, exp_w, exp_h) in tiers {
            let scale = dpi_to_scale(dpi);
            assert!(
                (scale - expected_scale).abs() < 1e-12,
                "dpi={dpi} scale mismatch: got {scale}, expected {expected_scale}"
            );
            let (crop, src) = compute_region_crop(mon_4k, scale, x, y, w, h).unwrap();
            assert_eq!(
                crop,
                CropRect {
                    x: exp_x,
                    y: exp_y,
                    width: exp_w,
                    height: exp_h,
                },
                "zero-drift crop mismatch for dpi={dpi}"
            );
            assert_eq!(
                src,
                PhysicalRect {
                    left: exp_x as i32,
                    top: exp_y as i32,
                    right: (exp_x + exp_w) as i32,
                    bottom: (exp_y + exp_h) as i32,
                }
            );
        }
    }

    #[test]
    fn tdd_twelve_even_and_min_boundary_dimension_table() {
        // 严格对齐 docs/TDD.md:926 的 12 组奇偶与极小边界宽高表
        let table: &[(u32, u32, u32, u32)] = &[
            (63, 47, 160, 120),
            (159, 119, 160, 120),
            (160, 120, 160, 120),
            (161, 121, 160, 120),
            (333, 255, 332, 254),
            (853, 481, 852, 480),
            (1279, 719, 1278, 718),
            (1365, 767, 1364, 766),
            (1919, 1079, 1918, 1078),
            (1920, 1080, 1920, 1080),
            (2561, 1441, 2560, 1440),
            (3839, 2159, 3838, 2158),
        ];

        assert_eq!(table.len(), 12);
        for &(in_w, in_h, exp_w, exp_h) in table {
            let (out_w, out_h) = align_even_min_dimensions(in_w, in_h);
            assert_eq!(
                (out_w, out_h),
                (exp_w, exp_h),
                "align mismatch for ({in_w}, {in_h})"
            );
            assert_eq!(out_w % 2, 0, "width must be even");
            assert_eq!(out_h % 2, 0, "height must be even");
            assert!(out_w >= 160, "width must be >= 160");
            assert!(out_h >= 120, "height must be >= 120");
        }
    }

    #[test]
    fn negative_origin_secondary_monitors_preserve_signed_coords_and_cursor_hotspot() {
        // 场景 A：左上方负物理坐标副屏 (-1920, -1080) -> (0, 0)，125% DPI (120)
        let mon_top_left = PhysicalRect {
            left: -1920,
            top: -1080,
            right: 0,
            bottom: 0,
        };
        let scale_125 = dpi_to_scale(120);
        // 逻辑选区 (160, 80, 800, 480) -> 物理局部 (200, 100, 1000, 600)
        // 全局物理矩形 (-1720, -980) -> (-720, -380)
        let (crop_a, src_a) =
            compute_region_crop(mon_top_left, scale_125, 160.0, 80.0, 800.0, 480.0).unwrap();
        assert_eq!(
            crop_a,
            CropRect {
                x: 200,
                y: 100,
                width: 1000,
                height: 600,
            }
        );
        assert_eq!(
            src_a,
            PhysicalRect {
                left: -1720,
                top: -980,
                right: -720,
                bottom: -380,
            }
        );

        // 点击选区精确中心 (-1220, -680)
        let (pt_center, in_b) = normalize_physical_point(src_a, -1220, -680);
        assert!(in_b);
        assert!((pt_center.x - 0.5).abs() < 1e-12);
        assert!((pt_center.y - 0.5).abs() < 1e-12);
        // 还原物理热点误差严格为 0.0px（远小于 <= 1.5px 门槛）
        let restored_x = src_a.left as f64 + pt_center.x * crop_a.width as f64;
        let restored_y = src_a.top as f64 + pt_center.y * crop_a.height as f64;
        let dist = ((restored_x - (-1220.0)).powi(2) + (restored_y - (-680.0)).powi(2)).sqrt();
        assert!(dist < 1e-9);

        // 框外点（回到主屏原点 (100, 100)）不截断且 in_bounds = false
        let (pt_out, out_b) = normalize_physical_point(src_a, 100, 100);
        assert!(!out_b);
        assert!((pt_out.x - 1.82).abs() < 1e-9);
        assert!((pt_out.y - 1.8).abs() < 1e-9);

        // 场景 B：左侧负物理坐标 2K 副屏 (-2560, 0) -> (0, 1440)，150% DPI (144)
        let mon_left = PhysicalRect {
            left: -2560,
            top: 0,
            right: 0,
            bottom: 1440,
        };
        let scale_150 = dpi_to_scale(144);
        // 逻辑选区 (100, 60, 1000, 600) -> 物理局部 (150, 90, 1500, 900)
        // 全局物理矩形 (-2410, 90) -> (-910, 990)
        let (crop_b, src_b) =
            compute_region_crop(mon_left, scale_150, 100.0, 60.0, 1000.0, 600.0).unwrap();
        assert_eq!(
            crop_b,
            CropRect {
                x: 150,
                y: 90,
                width: 1500,
                height: 900,
            }
        );
        assert_eq!(
            src_b,
            PhysicalRect {
                left: -2410,
                top: 90,
                right: -910,
                bottom: 990,
            }
        );

        // 左上边界点 (-2410, 90) 与右下边界点 (-910, 990)
        let (tl, tl_in) = normalize_physical_point(src_b, -2410, 90);
        assert!(tl_in);
        assert!((tl.x - 0.0).abs() < 1e-12);
        assert!((tl.y - 0.0).abs() < 1e-12);

        let (br, br_in) = normalize_physical_point(src_b, -910, 990);
        assert!(br_in);
        assert!((br.x - 1.0).abs() < 1e-12);
        assert!((br.y - 1.0).abs() < 1e-12);

        // 越过左边界 1px -> in_bounds = false
        let (outside_left, outside_in) = normalize_physical_point(src_b, -2411, 90);
        assert!(!outside_in);
        assert!(outside_left.x < 0.0);
    }

    #[test]
    fn crop_clamps_even_flush_edges_and_rejects_overflow_or_too_small() {
        let mon_qhd = PhysicalRect {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        // 150% DPI 贴满右边界：1707 * 1.5 = 2560.5 -> round 2561 -> 偶数对齐 2560，不越界
        let (qhd_crop, _) = compute_region_crop(mon_qhd, 1.5, 0.0, 0.0, 1707.0, 960.0).unwrap();
        assert_eq!((qhd_crop.width, qhd_crop.height), (2560, 1440));

        // PRD AC-1.1 奇数自定义区域 1281x719 物理像素自动对齐为偶数 1280x718
        let (ac11_crop, _) = compute_region_crop(mon_qhd, 1.0, 100.0, 100.0, 1281.0, 719.0).unwrap();
        assert_eq!((ac11_crop.width, ac11_crop.height), (1280, 718));
        assert_eq!(ac11_crop.width % 2, 0);
        assert_eq!(ac11_crop.height % 2, 0);

        // 超出边界拒绝
        assert_eq!(
            compute_region_crop(mon_qhd, 1.5, 0.0, 0.0, 1708.0, 960.0)
                .unwrap_err()
                .code,
            AppErrorCode::InvalidRegionBounds
        );
        // 贴右边距越界拒绝
        assert_eq!(
            compute_region_crop(mon_qhd, 1.0, 2450.0, 0.0, 160.0, 120.0)
                .unwrap_err()
                .code,
            AppErrorCode::InvalidRegionBounds
        );
        // 小于 160x120 拒绝
        assert_eq!(
            compute_region_crop(mon_qhd, 1.0, 0.0, 0.0, 159.0, 120.0)
                .unwrap_err()
                .code,
            AppErrorCode::InvalidRegionBounds
        );
        assert_eq!(
            compute_region_crop(mon_qhd, 1.0, 0.0, 0.0, 160.0, 119.0)
                .unwrap_err()
                .code,
            AppErrorCode::InvalidRegionBounds
        );
    }

    #[test]
    fn window_rect_maps_to_negative_monitor_local_logical_coords() {
        let mon_left = PhysicalRect {
            left: -2560,
            top: -360,
            right: 0,
            bottom: 1080,
        };
        // 窗口位于左侧副屏且左边缘轻微探出屏幕外 (-2580)，将被裁剪到显示器边界内
        let win_rect = PhysicalRect {
            left: -2580,
            top: -160,
            right: -1360,
            bottom: 640,
        };
        let local = physical_rect_to_monitor_local_logical(win_rect, mon_left, 1.25).unwrap();
        assert!((local.x - 0.0).abs() < 1e-9);
        assert!((local.y - 160.0).abs() < 1e-9);
        assert!((local.width - 960.0).abs() < 1e-9);
        assert!((local.height - 640.0).abs() < 1e-9);

        // 完全在显示器外的窗口返回 None
        let other_win = PhysicalRect {
            left: 100,
            top: 100,
            right: 900,
            bottom: 700,
        };
        assert!(physical_rect_to_monitor_local_logical(other_win, mon_left, 1.0).is_none());
    }
}

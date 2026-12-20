use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, CW_USEDEFAULT, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW,
};

use crate::capture::dpi::{compute_region_crop, dpi_to_scale, normalize_physical_point};
use crate::capture::wgc_session::{copy_bgra_region_strip_pitch, CropRect};
use crate::capture::window_affinity::{
    apply_and_verify_exclude_from_capture, evaluate_stealth_recording_policy,
    StealthRecordingAction, StealthState, WDA_EXCLUDEFROMCAPTURE_RAW,
};
use crate::commands::capture_cmd::PhysicalRect;
use crate::media::ffmpeg_cmd::{resolve_media_binary, spawn_media_command};
use crate::media::realtime_encoder::build_realtime_ffmpeg_args;

static P6_T3_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct P6T3TempDir {
    path: PathBuf,
}

impl P6T3TempDir {
    fn new(tag: &str) -> Self {
        let seq = P6_T3_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "xstudio_p6_t3_{}_{}_{}",
            std::process::id(),
            seq,
            tag
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("failed to create P6-T3 temp directory");
        Self { path: dir }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for P6T3TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn align_row_pitch(width: usize) -> usize {
    let raw = width * 4;
    (raw + 255) & !255
}

fn set_bgra_pixel(buf: &mut [u8], row_pitch: usize, x: usize, y: usize, r: u8, g: u8, b: u8) {
    let idx = y * row_pitch + x * 4;
    buf[idx] = b;
    buf[idx + 1] = g;
    buf[idx + 2] = r;
    buf[idx + 3] = 255;
}

/// 在带 D3D11 256 字节对齐 `RowPitch` 的虚拟显示器纹理中绘制精确物理像素靶标：
/// - 外围 1px 物理像素洋红警戒框 (#FF00FF)
/// - 紧贴内侧 1px 物理像素纯绿有效框 (#00FF00)
/// - 有效框几何中心 2×2 物理像素纯红靶心 (#FF0000)
fn build_monitor_target_bgra(
    mon_w: usize,
    mon_h: usize,
    green_x: usize,
    green_y: usize,
    green_w: usize,
    green_h: usize,
) -> (Vec<u8>, usize) {
    let row_pitch = align_row_pitch(mon_w);
    let mut buf = vec![0u8; row_pitch * mon_h];

    // 填充中性深灰背景 (#181A20)
    for y in 0..mon_h {
        for x in 0..mon_w {
            set_bgra_pixel(&mut buf, row_pitch, x, y, 0x18, 0x1A, 0x20);
        }
    }

    // 外围 1px 洋红警戒框 (#FF00FF)
    let mag_x0 = green_x - 1;
    let mag_y0 = green_y - 1;
    let mag_x1 = green_x + green_w;
    let mag_y1 = green_y + green_h;
    for x in mag_x0..=mag_x1 {
        set_bgra_pixel(&mut buf, row_pitch, x, mag_y0, 255, 0, 255);
        set_bgra_pixel(&mut buf, row_pitch, x, mag_y1, 255, 0, 255);
    }
    for y in mag_y0..=mag_y1 {
        set_bgra_pixel(&mut buf, row_pitch, mag_x0, y, 255, 0, 255);
        set_bgra_pixel(&mut buf, row_pitch, mag_x1, y, 255, 0, 255);
    }

    // 内侧有效区域中性底 (#111318)
    for y in (green_y + 1)..(green_y + green_h - 1) {
        for x in (green_x + 1)..(green_x + green_w - 1) {
            set_bgra_pixel(&mut buf, row_pitch, x, y, 0x11, 0x13, 0x18);
        }
    }

    // 紧贴内侧 1px 纯绿有效框 (#00FF00)
    for x in green_x..(green_x + green_w) {
        set_bgra_pixel(&mut buf, row_pitch, x, green_y, 0, 255, 0);
        set_bgra_pixel(&mut buf, row_pitch, x, green_y + green_h - 1, 0, 255, 0);
    }
    for y in green_y..(green_y + green_h) {
        set_bgra_pixel(&mut buf, row_pitch, green_x, y, 0, 255, 0);
        set_bgra_pixel(&mut buf, row_pitch, green_x + green_w - 1, y, 0, 255, 0);
    }

    // 几何中心 2×2 物理像素纯红靶心 (#FF0000)
    let cx = green_x + green_w / 2 - 1;
    let cy = green_y + green_h / 2 - 1;
    for dy in 0..2 {
        for dx in 0..2 {
            set_bgra_pixel(&mut buf, row_pitch, cx + dx, cy + dy, 255, 0, 0);
        }
    }

    (buf, row_pitch)
}

fn encode_bgra_frames_to_raw_mp4(
    frame_bgra: &[u8],
    width: u32,
    height: u32,
    fps: u32,
    frame_count: usize,
    output_path: &Path,
) {
    let ffmpeg = resolve_media_binary("ffmpeg").expect("ffmpeg must be available for P6-T3 QA");
    let args = build_realtime_ffmpeg_args(width, height, fps, "libx264", output_path);
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut child = spawn_media_command(
        &ffmpeg,
        &arg_refs,
        Stdio::piped(),
        Stdio::null(),
        Stdio::piped(),
    )
    .expect("spawn realtime ffmpeg encoder failed");

    {
        let mut stdin = child.stdin.take().expect("ffmpeg stdin missing");
        for _ in 0..frame_count {
            stdin
                .write_all(frame_bgra)
                .expect("write BGRA frame to ffmpeg stdin failed");
        }
        stdin.flush().expect("flush ffmpeg stdin failed");
    }

    let output = child.wait_with_output().expect("wait ffmpeg failed");
    assert!(
        output.status.success(),
        "realtime ffmpeg encode failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn decode_frame_rgb24(mp4_path: &Path, frame_index: usize) -> Vec<u8> {
    let ffmpeg = resolve_media_binary("ffmpeg").expect("ffmpeg must be available for P6-T3 QA");
    let vf = format!("select=eq(n\\,{frame_index})");
    let mp4_str = mp4_path.to_string_lossy().into_owned();
    let args = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        mp4_str.as_str(),
        "-vf",
        vf.as_str(),
        "-fps_mode",
        "vfr",
        "-vframes",
        "1",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "pipe:1",
    ];
    let child = spawn_media_command(
        &ffmpeg,
        &args,
        Stdio::null(),
        Stdio::piped(),
        Stdio::piped(),
    )
    .expect("spawn ffmpeg decode failed");
    let output = child.wait_with_output().expect("wait ffmpeg decode failed");
    assert!(
        output.status.success(),
        "ffmpeg decode frame {frame_index} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

/// 基于 BT.709 / YUV420p 往返真值的通道判定：
/// 洋红警戒色 (#FF00FF) 表现为 R 与 B 均显著高于 G；
/// 纯绿有效框 (#00FF00) 表现为 G 显著高于 R 与 B；
/// 纯红靶心 (#FF0000) 表现为 R 显著高于 G 与 B。
fn is_magenta_pixel(r: u8, g: u8, b: u8) -> bool {
    let min_rb = r.min(b) as i16;
    r >= 100 && b >= 100 && (min_rb - g as i16) >= 55
}

fn is_green_pixel(r: u8, g: u8, b: u8) -> bool {
    let max_rb = r.max(b) as i16;
    g >= 110 && (g as i16 - max_rb) >= 55
}

fn is_red_pixel(r: u8, g: u8, b: u8) -> bool {
    let max_gb = g.max(b) as i16;
    r >= 110 && (r as i16 - max_gb) >= 55
}

struct EdgeScanReport {
    top_green: usize,
    bottom_green: usize,
    left_green: usize,
    right_green: usize,
    magenta_total: usize,
    center_red: usize,
}

fn scan_target_frame_rgb24(rgb: &[u8], width: usize, height: usize) -> EdgeScanReport {
    assert_eq!(
        rgb.len(),
        width * height * 3,
        "decoded rgb24 byte length mismatch"
    );

    let px = |x: usize, y: usize| -> (u8, u8, u8) {
        let i = (y * width + x) * 3;
        (rgb[i], rgb[i + 1], rgb[i + 2])
    };

    let mut top_green = 0usize;
    let mut bottom_green = 0usize;
    let mut left_green = 0usize;
    let mut right_green = 0usize;

    for x in 0..width {
        let (r, g, b) = px(x, 0);
        if is_green_pixel(r, g, b) {
            top_green += 1;
        }
        let (r2, g2, b2) = px(x, height - 1);
        if is_green_pixel(r2, g2, b2) {
            bottom_green += 1;
        }
    }
    for y in 0..height {
        let (r, g, b) = px(0, y);
        if is_green_pixel(r, g, b) {
            left_green += 1;
        }
        let (r2, g2, b2) = px(width - 1, y);
        if is_green_pixel(r2, g2, b2) {
            right_green += 1;
        }
    }

    let mut magenta_total = 0usize;
    for y in 0..height {
        for x in 0..width {
            let (r, g, b) = px(x, y);
            if is_magenta_pixel(r, g, b) {
                magenta_total += 1;
            }
        }
    }

    let mut center_red = 0usize;
    let cx = width / 2;
    let cy = height / 2;
    for y in cy.saturating_sub(2)..=(cy + 1).min(height - 1) {
        for x in cx.saturating_sub(2)..=(cx + 1).min(width - 1) {
            let (r, g, b) = px(x, y);
            if is_red_pixel(r, g, b) {
                center_red += 1;
            }
        }
    }

    EdgeScanReport {
        top_green,
        bottom_green,
        left_green,
        right_green,
        magenta_total,
        center_red,
    }
}

#[test]
fn dpi_stealth_qa_target_crop_and_ffmpeg_zero_overflow() {
    let tmp = P6T3TempDir::new("dpi_target");

    struct DpiCase {
        label: &'static str,
        dpi: u32,
        mon_rect: PhysicalRect,
        css_x: f64,
        css_y: f64,
        css_w: f64,
        css_h: f64,
        expected_crop: CropRect,
    }

    let cases = [
        DpiCase {
            label: "primary_125pct_120dpi",
            dpi: 120,
            mon_rect: PhysicalRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            css_x: 160.0,
            css_y: 80.0,
            css_w: 512.0,
            css_h: 288.0,
            expected_crop: CropRect {
                x: 200,
                y: 100,
                width: 640,
                height: 360,
            },
        },
        DpiCase {
            label: "secondary_neg_left_125pct_120dpi",
            dpi: 120,
            mon_rect: PhysicalRect {
                left: -1920,
                top: -1080,
                right: 0,
                bottom: 0,
            },
            css_x: 160.0,
            css_y: 80.0,
            css_w: 512.0,
            css_h: 288.0,
            expected_crop: CropRect {
                x: 200,
                y: 100,
                width: 640,
                height: 360,
            },
        },
        DpiCase {
            label: "primary_150pct_144dpi",
            dpi: 144,
            mon_rect: PhysicalRect {
                left: 0,
                top: 0,
                right: 2560,
                bottom: 1440,
            },
            css_x: 100.0,
            css_y: 60.0,
            css_w: 640.0,
            css_h: 360.0,
            expected_crop: CropRect {
                x: 150,
                y: 90,
                width: 960,
                height: 540,
            },
        },
        DpiCase {
            label: "secondary_neg_left_150pct_144dpi",
            dpi: 144,
            mon_rect: PhysicalRect {
                left: -2560,
                top: 0,
                right: 0,
                bottom: 1440,
            },
            css_x: 100.0,
            css_y: 60.0,
            css_w: 640.0,
            css_h: 360.0,
            expected_crop: CropRect {
                x: 150,
                y: 90,
                width: 960,
                height: 540,
            },
        },
        DpiCase {
            label: "primary_200pct_192dpi",
            dpi: 192,
            mon_rect: PhysicalRect {
                left: 0,
                top: 0,
                right: 3840,
                bottom: 2160,
            },
            css_x: 160.0,
            css_y: 90.0,
            css_w: 480.0,
            css_h: 270.0,
            expected_crop: CropRect {
                x: 320,
                y: 180,
                width: 960,
                height: 540,
            },
        },
        DpiCase {
            label: "secondary_neg_top_200pct_192dpi",
            dpi: 192,
            mon_rect: PhysicalRect {
                left: -3840,
                top: -2160,
                right: 0,
                bottom: 0,
            },
            css_x: 160.0,
            css_y: 90.0,
            css_w: 480.0,
            css_h: 270.0,
            expected_crop: CropRect {
                x: 320,
                y: 180,
                width: 960,
                height: 540,
            },
        },
    ];

    for case in &cases {
        let scale = dpi_to_scale(case.dpi);
        let (crop, source_rect) = compute_region_crop(
            case.mon_rect,
            scale,
            case.css_x,
            case.css_y,
            case.css_w,
            case.css_h,
        )
        .unwrap_or_else(|e| panic!("[{}] compute_region_crop failed: {:?}", case.label, e));
        assert_eq!(crop, case.expected_crop, "[{}] crop mismatch", case.label);

        let mon_w = (case.mon_rect.right - case.mon_rect.left) as usize;
        let mon_h = (case.mon_rect.bottom - case.mon_rect.top) as usize;
        let (mon_bgra, row_pitch) = build_monitor_target_bgra(
            mon_w,
            mon_h,
            crop.x as usize,
            crop.y as usize,
            crop.width as usize,
            crop.height as usize,
        );

        // 1. 通过真实 wgc_session::copy_bgra_region_strip_pitch 剥离 RowPitch 并裁剪
        let mut cropped_bgra = Vec::new();
        copy_bgra_region_strip_pitch(
            &mon_bgra,
            row_pitch,
            crop.x as usize,
            crop.y as usize,
            crop.width as usize,
            crop.height as usize,
            &mut cropped_bgra,
        );
        assert_eq!(
            cropped_bgra.len(),
            (crop.width as usize) * (crop.height as usize) * 4,
            "[{}] cropped BGRA size mismatch",
            case.label
        );

        // 2. 通过真实 realtime_encoder::build_realtime_ffmpeg_args 编码为 raw_screen.mp4 并解码首帧 RGB24
        let mp4_path = tmp.join(&format!("{}_raw_screen.mp4", case.label));
        encode_bgra_frames_to_raw_mp4(&cropped_bgra, crop.width, crop.height, 30, 5, &mp4_path);
        let rgb = decode_frame_rgb24(&mp4_path, 0);
        let report = scan_target_frame_rgb24(&rgb, crop.width as usize, crop.height as usize);

        println!(
            "[P6-T3][DPI] {} (scale={:.2}x, crop={}x{}@({},{})): green_edges=(T={},B={},L={},R={}) magenta_total={} center_red={}",
            case.label,
            scale,
            crop.width,
            crop.height,
            crop.x,
            crop.y,
            report.top_green,
            report.bottom_green,
            report.left_green,
            report.right_green,
            report.magenta_total,
            report.center_red
        );

        assert!(
            report.top_green >= (crop.width as usize) * 9 / 10,
            "[{}] top green border missing: {}",
            case.label,
            report.top_green
        );
        assert!(
            report.bottom_green >= (crop.width as usize) * 9 / 10,
            "[{}] bottom green border missing: {}",
            case.label,
            report.bottom_green
        );
        assert!(
            report.left_green >= (crop.height as usize) * 9 / 10,
            "[{}] left green border missing: {}",
            case.label,
            report.left_green
        );
        assert!(
            report.right_green >= (crop.height as usize) * 9 / 10,
            "[{}] right green border missing: {}",
            case.label,
            report.right_green
        );
        assert_eq!(
            report.magenta_total, 0,
            "[{}] magenta border overflow detected: {} pixels",
            case.label, report.magenta_total
        );
        assert!(
            report.center_red >= 2,
            "[{}] center 2x2 red bullseye missing: {}",
            case.label,
            report.center_red
        );

        // 3. 校验全局物理点击点归一化到选区中心精确为 (0.5, 0.5)，误差 0.0px
        let global_center_x = source_rect.left + (crop.width as i32) / 2;
        let global_center_y = source_rect.top + (crop.height as i32) / 2;
        let (norm, in_bounds) =
            normalize_physical_point(source_rect, global_center_x, global_center_y);
        assert!(in_bounds, "[{}] center point should be in bounds", case.label);
        assert!((norm.x - 0.5).abs() < 1e-12);
        assert!((norm.y - 0.5).abs() < 1e-12);
    }

    // 4. 负例灵敏度自校验：
    // 4a. 1px 越界：洋红(#FF00FF)与纯绿(#00FF00)在 YUV420p 同 2x2 色度块内互补抵消，导致边缘纯绿丢失或检出洋红，必然触发拦截
    let (mon_bgra, row_pitch) = build_monitor_target_bgra(1280, 720, 200, 100, 640, 360);
    let mut shifted1_bgra = Vec::new();
    copy_bgra_region_strip_pitch(&mon_bgra, row_pitch, 199, 100, 640, 360, &mut shifted1_bgra);
    let shifted1_mp4 = tmp.join("negative_shifted_1px.mp4");
    encode_bgra_frames_to_raw_mp4(&shifted1_bgra, 640, 360, 30, 3, &shifted1_mp4);
    let shifted1_rgb = decode_frame_rgb24(&shifted1_mp4, 0);
    let shifted1_report = scan_target_frame_rgb24(&shifted1_rgb, 640, 360);
    println!(
        "[P6-T3][DPI][NEGATIVE-SANITY-1PX] 1px-shifted crop: left_green={} right_green={} magenta_total={}",
        shifted1_report.left_green, shifted1_report.right_green, shifted1_report.magenta_total
    );
    assert!(
        shifted1_report.left_green == 0 || shifted1_report.magenta_total > 0,
        "1px overflow negative sanity check failed: neither green edge loss nor magenta detected"
    );

    // 4b. 2px 越界：洋红与外部深灰背景同块不再与纯绿互补抵消，洋红检测器必然直接检出 > 0 像素
    let mut shifted2_bgra = Vec::new();
    copy_bgra_region_strip_pitch(&mon_bgra, row_pitch, 198, 100, 640, 360, &mut shifted2_bgra);
    let shifted2_mp4 = tmp.join("negative_shifted_2px.mp4");
    encode_bgra_frames_to_raw_mp4(&shifted2_bgra, 640, 360, 30, 3, &shifted2_mp4);
    let shifted2_rgb = decode_frame_rgb24(&shifted2_mp4, 0);
    let shifted2_report = scan_target_frame_rgb24(&shifted2_rgb, 640, 360);
    println!(
        "[P6-T3][DPI][NEGATIVE-SANITY-2PX] 2px-shifted crop: magenta_total={} (spec: > 0)",
        shifted2_report.magenta_total
    );
    assert!(
        shifted2_report.magenta_total > 0,
        "2px overflow negative sanity check failed: detector did not catch magenta border"
    );
}

#[test]
fn dpi_stealth_qa_solid_bg_max_channel_delta_and_wda_readback() {
    // 1. 验证 WDA_EXCLUDEFROMCAPTURE 常量、策略与真实 Win32 窗口句柄回读等于 0x00000011
    assert_eq!(WDA_EXCLUDEFROMCAPTURE_RAW, 0x0000_0011);
    assert_eq!(
        evaluate_stealth_recording_policy(StealthState::new(true, true), true),
        StealthRecordingAction::KeepFloatingVisible
    );
    assert_eq!(
        evaluate_stealth_recording_policy(StealthState::new(false, true), true),
        StealthRecordingAction::HideFloatingAndUseTray
    );

    let class_name: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let title: Vec<u16> = "XStudioP6T3StealthProbe\0".encode_utf16().collect();
    // SAFETY: 使用系统内置预定义窗口类 "STATIC" 创建不可见工具窗口用于真实测试 SetWindowDisplayAffinity/GetWindowDisplayAffinity，并在本函数末尾销毁。
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            160,
            120,
            None,
            None,
            Some(HINSTANCE(std::ptr::null_mut())),
            None,
        )
    }
    .expect("CreateWindowExW for stealth WDA readback test failed");

    let wda_verified = apply_and_verify_exclude_from_capture(hwnd);
    // SAFETY: hwnd 为刚刚创建的有效窗口句柄，立即销毁释放资源。
    let _ = unsafe { DestroyWindow(hwnd) };
    println!(
        "[P6-T3][STEALTH] Win32 SetWindowDisplayAffinity/GetWindowDisplayAffinity(0x00000011) readback={wda_verified}"
    );
    assert!(
        wda_verified,
        "Win32 WDA_EXCLUDEFROMCAPTURE (0x00000011) readback failed on current Windows host"
    );

    // 2. 基准纯色背景 #1E3A5F (R=30, G=58, B=95) 经真实 realtime_encoder 编解码 2 秒（60 帧）
    const R0: u8 = 30;
    const G0: u8 = 58;
    const B0: u8 = 95;
    const W: u32 = 1280;
    const H: u32 = 720;

    let tmp = P6T3TempDir::new("stealth_bg");
    let mut solid_bgra = vec![0u8; (W as usize) * (H as usize) * 4];
    for chunk in solid_bgra.chunks_exact_mut(4) {
        chunk[0] = B0;
        chunk[1] = G0;
        chunk[2] = R0;
        chunk[3] = 255;
    }

    let mp4_path = tmp.join("stealth_raw_screen.mp4");
    encode_bgra_frames_to_raw_mp4(&solid_bgra, W, H, 30, 60, &mp4_path);
    let mid_rgb = decode_frame_rgb24(&mp4_path, 30);
    assert_eq!(mid_rgb.len(), (W as usize) * (H as usize) * 3);

    let mut max_delta: u8 = 0;
    let mut worst_rgb = (0u8, 0u8, 0u8);
    for px in mid_rgb.chunks_exact(3) {
        let dr = px[0].abs_diff(R0);
        let dg = px[1].abs_diff(G0);
        let db = px[2].abs_diff(B0);
        let d = dr.max(dg).max(db);
        if d > max_delta {
            max_delta = d;
            worst_rgb = (px[0], px[1], px[2]);
        }
    }

    println!(
        "[P6-T3][STEALTH] #1E3A5F (30,58,95) 1280x720 mid-frame#30 max_channel_delta={max_delta} worst_rgb={worst_rgb:?} (spec: <= 2)"
    );
    assert!(
        max_delta <= 2,
        "Stealth solid background max channel delta {max_delta} > 2 (worst_rgb={worst_rgb:?})"
    );

    // 3. 负例灵敏度自校验：若画面中央出现 4% 不透明度浅色残影（模拟未隐身悬浮岛/虚线框），色差必然 > 2
    let mut ghost_bgra = solid_bgra;
    for y in 330..390 {
        for x in 540..740 {
            let idx = (y * (W as usize) + x) * 4;
            // 叠加 4% 不透明度纯白 (#FFFFFF) 残影
            ghost_bgra[idx] = ((B0 as f32) * 0.96 + 255.0 * 0.04).round() as u8;
            ghost_bgra[idx + 1] = ((G0 as f32) * 0.96 + 255.0 * 0.04).round() as u8;
            ghost_bgra[idx + 2] = ((R0 as f32) * 0.96 + 255.0 * 0.04).round() as u8;
        }
    }
    let ghost_mp4 = tmp.join("stealth_negative_ghost.mp4");
    encode_bgra_frames_to_raw_mp4(&ghost_bgra, W, H, 30, 5, &ghost_mp4);
    let ghost_rgb = decode_frame_rgb24(&ghost_mp4, 2);
    let mut ghost_max_delta: u8 = 0;
    for px in ghost_rgb.chunks_exact(3) {
        let d = px[0]
            .abs_diff(R0)
            .max(px[1].abs_diff(G0))
            .max(px[2].abs_diff(B0));
        if d > ghost_max_delta {
            ghost_max_delta = d;
        }
    }
    println!(
        "[P6-T3][STEALTH][NEGATIVE-SANITY] 4%-alpha ghost overlay max_channel_delta={ghost_max_delta} (spec: > 2)"
    );
    assert!(
        ghost_max_delta > 2,
        "Negative sanity check failed: 4%-alpha ghost overlay was not caught (delta={ghost_max_delta})"
    );
}

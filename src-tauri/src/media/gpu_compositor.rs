//! Offscreen `wgpu` 6-layer compositor and lock-free NV12 compute packer.
//! Eliminates WebView2 Canvas2D CPU rendering and loopback RGBA HTTP transfers
//! across all export resolutions (1080p / 2K / 4K).

use bytemuck::{Pod, Zeroable};
use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, PathBuilder, Pixmap,
    Point, Rect as SkiaRect, SpreadMode, Stroke, Transform,
};

use crate::media::scene_eval::{
    compute_contained_rect, compute_inverse_camera_homography, fit_card_rect,
    get_raw_header_height, parse_hex_color, FrameSceneParams, MAX_BORDER_WIDTH,
    REFERENCE_PADDING_WIDTH, REFERENCE_SHORT_EDGE,
};
use crate::project::schema::{
    AppearanceConfig, BackgroundPresetId, CursorClickEffect, CursorKind, CursorRenderStyle,
    FrameStyle,
};

const CURSOR_CELL_SIZE: u32 = 128;
const CURSOR_ATLAS_CELLS: u32 = 5;
const CURSOR_ATLAS_WIDTH: u32 = CURSOR_CELL_SIZE * CURSOR_ATLAS_CELLS;
const CURSOR_ATLAS_HEIGHT: u32 = CURSOR_CELL_SIZE;
// Logical span [-24, 24] mapped to [0, 128] -> scale = 128 / 48
const CURSOR_LOGICAL_HALF: f32 = 24.0;
const CURSOR_RASTER_SCALE: f32 = CURSOR_CELL_SIZE as f32 / (CURSOR_LOGICAL_HALF * 2.0);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SceneUniforms {
    canvas_info: [f32; 4],
    inv_h0: [f32; 4],
    inv_h1: [f32; 4],
    inv_h2: [f32; 4],
    card_rect: [f32; 4],
    video_rect: [f32; 4],
    frame_info: [f32; 4],
    bg_stop0: [f32; 4],
    bg_stop1: [f32; 4],
    bg_stop2: [f32; 4],
    border_color: [f32; 4],
    cursor_info0: [f32; 4],
    cursor_info1: [f32; 4],
    cursor_info2: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PackUniforms {
    width: u32,
    height: u32,
    _pad0: u32,
    _pad1: u32,
}

fn background_stops(id: BackgroundPresetId) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let hex = match id {
        BackgroundPresetId::Ocean => ("#0F2027", "#203A43", "#2C5364"),
        BackgroundPresetId::Cobalt => ("#0B1F4D", "#18479E", "#3A7BD5"),
        BackgroundPresetId::Sunset => ("#2B1B2E", "#8E3A3E", "#DA7A52"),
        BackgroundPresetId::Forest => ("#132A24", "#264E46", "#4A7C6F"),
        BackgroundPresetId::Warmpaper => ("#EAE8E1", "#F5F4EF", "#E2DFD6"),
        BackgroundPresetId::Slate => ("#1C1C1E", "#2C2C2E", "#3A3A3C"),
        BackgroundPresetId::Violet => ("#1A1334", "#3D2B78", "#6B4C9A"),
        BackgroundPresetId::Mint => ("#D9E4DC", "#EDF2EE", "#C7D8CD"),
    };
    (
        parse_hex_color(hex.0),
        parse_hex_color(hex.1),
        parse_hex_color(hex.2),
    )
}

fn build_cursor_path(kind: CursorKind) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    match kind {
        CursorKind::Ibeam => {
            pb.move_to(-5.0, -9.0);
            pb.line_to(5.0, -9.0);
            pb.line_to(5.0, -7.0);
            pb.line_to(1.2, -7.0);
            pb.line_to(1.2, 7.0);
            pb.line_to(5.0, 7.0);
            pb.line_to(5.0, 9.0);
            pb.line_to(-5.0, 9.0);
            pb.line_to(-5.0, 7.0);
            pb.line_to(-1.2, 7.0);
            pb.line_to(-1.2, -7.0);
            pb.line_to(-5.0, -7.0);
            pb.close();
        }
        CursorKind::Hand => {
            pb.move_to(0.0, 0.0);
            pb.cubic_to(-1.4, 0.0, -2.2, 1.0, -2.2, 2.4);
            pb.line_to(-2.2, 11.2);
            pb.line_to(-4.6, 9.2);
            pb.cubic_to(-5.6, 8.3, -7.1, 8.5, -7.9, 9.5);
            pb.cubic_to(-8.6, 10.4, -8.4, 11.8, -7.5, 12.6);
            pb.line_to(-1.8, 18.8);
            pb.cubic_to(-0.8, 19.9, 0.6, 20.5, 2.1, 20.5);
            pb.line_to(7.6, 20.5);
            pb.cubic_to(10.2, 20.5, 12.0, 18.5, 12.0, 15.9);
            pb.line_to(12.0, 10.4);
            pb.cubic_to(12.0, 9.0, 10.9, 8.0, 9.6, 8.0);
            pb.cubic_to(9.0, 8.0, 8.5, 8.2, 8.1, 8.6);
            pb.line_to(8.1, 8.0);
            pb.cubic_to(8.1, 6.7, 7.0, 5.7, 5.7, 5.7);
            pb.cubic_to(5.1, 5.7, 4.6, 5.9, 4.2, 6.3);
            pb.line_to(4.2, 5.9);
            pb.cubic_to(4.2, 4.6, 3.2, 3.7, 2.0, 3.7);
            pb.line_to(2.0, 2.4);
            pb.cubic_to(2.0, 1.0, 1.3, 0.0, 0.0, 0.0);
            pb.close();
        }
        CursorKind::Crosshair => {
            pb.move_to(-1.3, -10.0);
            pb.line_to(1.3, -10.0);
            pb.line_to(1.3, -1.3);
            pb.line_to(10.0, -1.3);
            pb.line_to(10.0, 1.3);
            pb.line_to(1.3, 1.3);
            pb.line_to(1.3, 10.0);
            pb.line_to(-1.3, 10.0);
            pb.line_to(-1.3, 1.3);
            pb.line_to(-10.0, 1.3);
            pb.line_to(-10.0, -1.3);
            pb.line_to(-1.3, -1.3);
            pb.close();
        }
        CursorKind::Wait => {
            pb.move_to(-6.5, -9.0);
            pb.line_to(6.5, -9.0);
            pb.line_to(6.5, -6.8);
            pb.line_to(1.8, -0.8);
            pb.line_to(1.8, 0.8);
            pb.line_to(6.5, 6.8);
            pb.line_to(6.5, 9.0);
            pb.line_to(-6.5, 9.0);
            pb.line_to(-6.5, 6.8);
            pb.line_to(-1.8, 0.8);
            pb.line_to(-1.8, -0.8);
            pb.line_to(-6.5, -6.8);
            pb.close();
        }
        CursorKind::Arrow | CursorKind::Other => {
            pb.move_to(0.0, 0.0);
            pb.line_to(0.0, 19.5);
            pb.line_to(4.8, 15.1);
            pb.line_to(8.2, 21.8);
            pb.line_to(10.9, 20.5);
            pb.line_to(7.5, 13.7);
            pb.line_to(13.6, 13.7);
            pb.close();
        }
    }
    pb.finish()
}

fn rasterize_cursor_cell(pixmap: &mut Pixmap, cell_idx: u32, style: CursorRenderStyle, kind: CursorKind) {
    let origin_x = (cell_idx * CURSOR_CELL_SIZE) as f32 + (CURSOR_CELL_SIZE as f32 * 0.5);
    let origin_y = CURSOR_CELL_SIZE as f32 * 0.5;
    let tf = Transform::from_translate(origin_x, origin_y)
        .pre_scale(CURSOR_RASTER_SCALE, CURSOR_RASTER_SCALE);

    let mut stroke = Stroke {
        width: 1.7,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    match style {
        CursorRenderStyle::Hidden => {}
        CursorRenderStyle::Dot => {
            if let Some(circle) = PathBuilder::from_circle(0.0, 0.0, 11.0) {
                let mut fill = Paint::default();
                fill.set_color_rgba8(218, 122, 82, (0.88 * 255.0) as u8);
                fill.anti_alias = true;
                pixmap.fill_path(&circle, &fill, FillRule::Winding, tf, None);

                let mut outline = Paint::default();
                outline.set_color(Color::WHITE);
                outline.anti_alias = true;
                stroke.width = 2.5;
                pixmap.stroke_path(&circle, &outline, &stroke, tf, None);
            }
        }
        CursorRenderStyle::White => {
            if let Some(path) = build_cursor_path(kind) {
                let mut fill = Paint::default();
                fill.set_color(Color::WHITE);
                fill.anti_alias = true;
                pixmap.fill_path(&path, &fill, FillRule::Winding, tf, None);

                let mut outline = Paint::default();
                outline.set_color_rgba8(24, 24, 27, 255);
                outline.anti_alias = true;
                stroke.width = 1.6;
                pixmap.stroke_path(&path, &outline, &stroke, tf, None);
            }
        }
        CursorRenderStyle::Terracotta => {
            let mut pb = PathBuilder::new();
            pb.move_to(0.0, 0.0);
            pb.line_to(0.0, 19.0);
            pb.line_to(5.5, 14.2);
            pb.line_to(13.8, 13.4);
            pb.close();
            if let Some(path) = pb.finish() {
                let mut fill = Paint::default();
                if let Some(shader) = LinearGradient::new(
                    Point::from_xy(0.0, 0.0),
                    Point::from_xy(14.0, 20.0),
                    vec![
                        GradientStop::new(0.0, Color::from_rgba8(242, 145, 102, 255)),
                        GradientStop::new(1.0, Color::from_rgba8(196, 99, 63, 255)),
                    ],
                    SpreadMode::Pad,
                    Transform::identity(),
                ) {
                    fill.shader = shader;
                }
                fill.anti_alias = true;
                pixmap.fill_path(&path, &fill, FillRule::Winding, tf, None);

                let mut outline = Paint::default();
                outline.set_color(Color::WHITE);
                outline.anti_alias = true;
                stroke.width = 1.7;
                pixmap.stroke_path(&path, &outline, &stroke, tf, None);
            }
        }
        CursorRenderStyle::Gradient => {
            let mut pb = PathBuilder::new();
            pb.move_to(0.0, 0.0);
            pb.line_to(15.5, 12.2);
            pb.line_to(7.4, 13.5);
            pb.line_to(2.4, 19.5);
            pb.close();
            if let Some(path) = pb.finish() {
                let mut fill = Paint::default();
                if let Some(shader) = LinearGradient::new(
                    Point::from_xy(0.0, 0.0),
                    Point::from_xy(16.0, 20.0),
                    vec![
                        GradientStop::new(0.0, Color::from_rgba8(96, 165, 250, 255)),
                        GradientStop::new(0.5, Color::from_rgba8(167, 139, 250, 255)),
                        GradientStop::new(1.0, Color::from_rgba8(244, 114, 182, 255)),
                    ],
                    SpreadMode::Pad,
                    Transform::identity(),
                ) {
                    fill.shader = shader;
                }
                fill.anti_alias = true;
                pixmap.fill_path(&path, &fill, FillRule::Winding, tf, None);

                let mut outline = Paint::default();
                outline.set_color_rgba8(255, 255, 255, (0.9 * 255.0) as u8);
                outline.anti_alias = true;
                stroke.width = 1.5;
                pixmap.stroke_path(&path, &outline, &stroke, tf, None);
            }
        }
        CursorRenderStyle::Pencil => {
            let ptf = tf.pre_rotate(-45.0);
            stroke.width = 1.2;
            let mut outline = Paint::default();
            outline.set_color_rgba8(24, 24, 27, 255);
            outline.anti_alias = true;

            let mut pb = PathBuilder::new();
            pb.move_to(0.0, 0.0);
            pb.line_to(3.5, 6.0);
            pb.line_to(-3.5, 6.0);
            pb.close();
            if let Some(tip) = pb.finish() {
                let mut fill = Paint::default();
                fill.set_color_rgba8(253, 230, 138, 255);
                fill.anti_alias = true;
                pixmap.fill_path(&tip, &fill, FillRule::Winding, ptf, None);
                pixmap.stroke_path(&tip, &outline, &stroke, ptf, None);
            }
            let mut pb2 = PathBuilder::new();
            pb2.move_to(0.0, 0.0);
            pb2.line_to(1.3, 2.4);
            pb2.line_to(-1.3, 2.4);
            pb2.close();
            if let Some(lead) = pb2.finish() {
                pixmap.fill_path(&lead, &outline, FillRule::Winding, ptf, None);
            }
            if let Some(body) = SkiaRect::from_xywh(-3.5, 6.0, 7.0, 13.0).map(PathBuilder::from_rect)
            {
                let mut fill = Paint::default();
                fill.set_color_rgba8(251, 191, 36, 255);
                fill.anti_alias = true;
                pixmap.fill_path(&body, &fill, FillRule::Winding, ptf, None);
                pixmap.stroke_path(&body, &outline, &stroke, ptf, None);
            }
            if let Some(eraser) =
                SkiaRect::from_xywh(-3.5, 19.0, 7.0, 3.6).map(PathBuilder::from_rect)
            {
                let mut fill = Paint::default();
                fill.set_color_rgba8(248, 113, 113, 255);
                fill.anti_alias = true;
                pixmap.fill_path(&eraser, &fill, FillRule::Winding, ptf, None);
                pixmap.stroke_path(&eraser, &outline, &stroke, ptf, None);
            }
        }
        CursorRenderStyle::Hand => {
            if let Some(path) = build_cursor_path(CursorKind::Hand) {
                let mut fill = Paint::default();
                fill.set_color(Color::WHITE);
                fill.anti_alias = true;
                pixmap.fill_path(&path, &fill, FillRule::Winding, tf, None);

                let mut outline = Paint::default();
                outline.set_color_rgba8(24, 24, 27, 255);
                outline.anti_alias = true;
                stroke.width = 1.5;
                pixmap.stroke_path(&path, &outline, &stroke, tf, None);
            }
        }
        CursorRenderStyle::Neon => {
            if let Some(path) = build_cursor_path(kind) {
                let mut cyan = Paint::default();
                cyan.set_color_rgba8(34, 211, 238, (0.78 * 255.0) as u8);
                cyan.anti_alias = true;
                pixmap.fill_path(
                    &path,
                    &cyan,
                    FillRule::Winding,
                    tf.pre_translate(2.6, 2.2),
                    None,
                );

                let mut pink = Paint::default();
                pink.set_color_rgba8(236, 72, 153, (0.78 * 255.0) as u8);
                pink.anti_alias = true;
                pixmap.fill_path(
                    &path,
                    &pink,
                    FillRule::Winding,
                    tf.pre_translate(1.3, 1.1),
                    None,
                );

                let mut fill = Paint::default();
                fill.set_color(Color::WHITE);
                fill.anti_alias = true;
                pixmap.fill_path(&path, &fill, FillRule::Winding, tf, None);

                let mut outline = Paint::default();
                outline.set_color_rgba8(24, 24, 27, 255);
                outline.anti_alias = true;
                stroke.width = 1.3;
                pixmap.stroke_path(&path, &outline, &stroke, tf, None);
            }
        }
        CursorRenderStyle::System => {
            if let Some(path) = build_cursor_path(kind) {
                let mut fill = Paint::default();
                fill.set_color_rgba8(24, 24, 27, 255);
                fill.anti_alias = true;
                pixmap.fill_path(&path, &fill, FillRule::Winding, tf, None);

                let mut outline = Paint::default();
                outline.set_color(Color::WHITE);
                outline.anti_alias = true;
                stroke.width = 1.7;
                pixmap.stroke_path(&path, &outline, &stroke, tf, None);
            }
        }
    }
}

fn build_cursor_atlas_rgba(style: CursorRenderStyle) -> Vec<u8> {
    let mut pixmap = Pixmap::new(CURSOR_ATLAS_WIDTH, CURSOR_ATLAS_HEIGHT)
        .expect("cursor atlas dimensions are non-zero");
    let kinds = [
        CursorKind::Arrow,
        CursorKind::Ibeam,
        CursorKind::Hand,
        CursorKind::Crosshair,
        CursorKind::Wait,
    ];
    for (idx, &kind) in kinds.iter().enumerate() {
        rasterize_cursor_cell(&mut pixmap, idx as u32, style, kind);
    }
    pixmap.take()
}

fn cursor_kind_to_index(kind: CursorKind) -> f32 {
    match kind {
        CursorKind::Ibeam => 1.0,
        CursorKind::Hand => 2.0,
        CursorKind::Crosshair => 3.0,
        CursorKind::Wait => 4.0,
        CursorKind::Arrow | CursorKind::Other => 0.0,
    }
}

fn click_effect_to_f32(effect: CursorClickEffect) -> f32 {
    match effect {
        CursorClickEffect::Press => 0.0,
        CursorClickEffect::Ring => 1.0,
        CursorClickEffect::DoubleRing => 2.0,
        CursorClickEffect::Halo => 3.0,
        CursorClickEffect::Burst => 4.0,
        CursorClickEffect::Sparks => 5.0,
    }
}

pub const READBACK_SLOTS: usize = 3;

pub struct GpuExportCompositor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    out_width: u32,
    out_height: u32,
    decode_width: u32,
    decode_height: u32,
    nv12_bytes: usize,
    src_y_tex: wgpu::Texture,
    src_uv_tex: wgpu::Texture,
    out_rgba_view: wgpu::TextureView,
    scene_uniform_buf: wgpu::Buffer,
    render_pipeline: wgpu::RenderPipeline,
    render_bind_group: wgpu::BindGroup,
    compute_pipeline: wgpu::ComputePipeline,
    compute_bind_group: wgpu::BindGroup,
    nv12_storage_buf: wgpu::Buffer,
    readback_bufs: [wgpu::Buffer; READBACK_SLOTS],
}

impl GpuExportCompositor {
    pub fn new(
        out_width: u32,
        out_height: u32,
        decode_width: u32,
        decode_height: u32,
        cursor_style: CursorRenderStyle,
    ) -> Result<Self, String> {
        if out_width == 0 || out_height == 0 || out_width % 4 != 0 || out_height % 2 != 0 {
            return Err(format!(
                "GPU 合成输出分辨率必须满足宽为 4 的倍数且高为偶数: {out_width}x{out_height}"
            ));
        }
        if decode_width < 2 || decode_height < 2 || decode_width % 2 != 0 || decode_height % 2 != 0 {
            return Err(format!(
                "GPU 合成解码分辨率必须为正偶数: {decode_width}x{decode_height}"
            ));
        }

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
            ..Default::default()
        });

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .or_else(|| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
        })
        .ok_or_else(|| "未找到可用的 GPU 或软件渲染适配器 (wgpu)".to_string())?;

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("xstudio-export-gpu-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults()
                    .using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .map_err(|err| format!("初始化 GPU 设备失败: {err}"))?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("xstudio-export-composite-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("composite.wgsl").into()),
        });

        let src_y_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("export-src-y"),
            size: wgpu::Extent3d {
                width: decode_width,
                height: decode_height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let src_uv_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("export-src-uv"),
            size: wgpu::Extent3d {
                width: decode_width / 2,
                height: decode_height / 2,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let cursor_atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("export-cursor-atlas"),
            size: wgpu::Extent3d {
                width: CURSOR_ATLAS_WIDTH,
                height: CURSOR_ATLAS_HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_bytes = build_cursor_atlas_rgba(cursor_style);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &cursor_atlas_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &atlas_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(CURSOR_ATLAS_WIDTH * 4),
                rows_per_image: Some(CURSOR_ATLAS_HEIGHT),
            },
            wgpu::Extent3d {
                width: CURSOR_ATLAS_WIDTH,
                height: CURSOR_ATLAS_HEIGHT,
                depth_or_array_layers: 1,
            },
        );

        let out_rgba_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("export-out-rgba"),
            size: wgpu::Extent3d {
                width: out_width,
                height: out_height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let out_rgba_view = out_rgba_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("export-linear-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let scene_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("export-scene-uniforms"),
            size: std::mem::size_of::<SceneUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let render_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("export-render-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let render_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("export-render-bg"),
            layout: &render_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scene_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &src_y_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        &src_uv_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(
                        &cursor_atlas_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&linear_sampler),
                },
            ],
        });

        let render_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("export-render-layout"),
            bind_group_layouts: &[&render_bgl],
            push_constant_ranges: &[],
        });

        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("export-render-pipeline"),
            layout: Some(&render_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let nv12_bytes = (out_width as usize) * (out_height as usize) * 3 / 2;
        let nv12_storage_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("export-nv12-storage"),
            size: nv12_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });

        let readback_bufs = [
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("export-nv12-readback-0"),
                size: nv12_bytes as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("export-nv12-readback-1"),
                size: nv12_bytes as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("export-nv12-readback-2"),
                size: nv12_bytes as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
        ];

        let pack_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("export-pack-uniforms"),
            size: std::mem::size_of::<PackUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pack_u = PackUniforms {
            width: out_width,
            height: out_height,
            _pad0: 0,
            _pad1: 0,
        };
        queue.write_buffer(&pack_uniform_buf, 0, bytemuck::bytes_of(&pack_u));

        let compute_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("export-compute-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let compute_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("export-compute-bg"),
            layout: &compute_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: pack_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&out_rgba_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: nv12_storage_buf.as_entire_binding(),
                },
            ],
        });

        let compute_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("export-compute-layout"),
            bind_group_layouts: &[&compute_bgl],
            push_constant_ranges: &[],
        });

        let compute_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("export-pack-nv12-pipeline"),
            layout: Some(&compute_layout),
            module: &shader,
            entry_point: Some("cs_pack_nv12"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });

        Ok(Self {
            device,
            queue,
            out_width,
            out_height,
            decode_width,
            decode_height,
            nv12_bytes,
            src_y_tex,
            src_uv_tex,
            out_rgba_view,
            scene_uniform_buf,
            render_pipeline,
            render_bind_group,
            compute_pipeline,
            compute_bind_group,
            nv12_storage_buf,
            readback_bufs,
        })
    }

    pub fn nv12_frame_bytes(&self) -> usize {
        self.nv12_bytes
    }

    fn build_uniforms(
        &self,
        appearance: &AppearanceConfig,
        scene: &FrameSceneParams,
        has_source: bool,
    ) -> SceneUniforms {
        let w = self.out_width as f64;
        let h = self.out_height as f64;
        let scale_factor = w.min(h) / REFERENCE_SHORT_EDGE;
        let show_bg = appearance.show_background;

        let raw_header_h = get_raw_header_height(appearance.frame_style, scale_factor);
        let req_padding = if show_bg {
            appearance.padding * (w / REFERENCE_PADDING_WIDTH)
        } else {
            0.0
        };
        let card = fit_card_rect(
            w,
            h,
            scene.source_width as f64,
            scene.source_height as f64,
            req_padding,
            raw_header_h,
        );
        let header_h = if appearance.frame_style == FrameStyle::None {
            0.0
        } else {
            raw_header_h.min(card.height * 0.3)
        };
        let content_y = card.y + header_h;
        let content_h = (card.height - header_h).max(0.0);
        let video_rect = compute_contained_rect(
            card.x,
            content_y,
            card.width,
            content_h,
            scene.source_width as f64,
            scene.source_height as f64,
        );

        let inv_h = compute_inverse_camera_homography(
            w,
            h,
            appearance,
            scene.zoom,
            card,
            scene.output_time_sec,
        );

        let corner_radius = (appearance.corner_radius.max(0.0) * scale_factor) as f32;
        let shadow_strength = if show_bg {
            (appearance.shadow_intensity.clamp(0.0, 100.0) / 100.0) as f32
        } else {
            0.0
        };
        let border_w_clamped = if appearance.border_width.is_finite() {
            appearance.border_width.clamp(0.0, MAX_BORDER_WIDTH)
        } else {
            0.0
        };
        let border_w_scaled = (border_w_clamped * scale_factor) as f32;
        let border_rgb = parse_hex_color(&appearance.border_color);
        let (s0, s1, s2) = background_stops(appearance.background_id);
        let frame_style_f = match appearance.frame_style {
            FrameStyle::None => 0.0,
            FrameStyle::Win11 => 1.0,
            FrameStyle::Browser => 2.0,
        };

        let (cursor_info0, cursor_info1, cursor_info2) = if let Some(cur) = scene.cursor {
            if cur.style != CursorRenderStyle::Hidden
                && cur.position.x >= 0.0
                && cur.position.x <= 1.0
                && cur.position.y >= 0.0
                && cur.position.y <= 1.0
            {
                let cx = (video_rect.x + cur.position.x * video_rect.width) as f32;
                let cy = (video_rect.y + cur.position.y * video_rect.height) as f32;
                let draw_scale =
                    (cur.scale.max(0.1) * cur.press_scale.max(0.1) * scale_factor) as f32;
                let cos_r = cur.rotation_radians.cos() as f32;
                let sin_r = cur.rotation_radians.sin() as f32;
                let kind_idx = cursor_kind_to_index(cur.cursor_kind);
                let click_phase = cur.click_phase.map(|v| v as f32).unwrap_or(-1.0);
                (
                    [cx, cy, cur.opacity.clamp(0.0, 1.0) as f32, draw_scale],
                    [cos_r, sin_r, kind_idx, click_phase],
                    [
                        click_effect_to_f32(cur.click_effect),
                        if has_source { 1.0 } else { 0.0 },
                        0.0,
                        0.0,
                    ],
                )
            } else {
                (
                    [0.0; 4],
                    [1.0, 0.0, -1.0, -1.0],
                    [0.0, if has_source { 1.0 } else { 0.0 }, 0.0, 0.0],
                )
            }
        } else {
            (
                [0.0; 4],
                [1.0, 0.0, -1.0, -1.0],
                [0.0, if has_source { 1.0 } else { 0.0 }, 0.0, 0.0],
            )
        };

        SceneUniforms {
            canvas_info: [
                self.out_width as f32,
                self.out_height as f32,
                scale_factor as f32,
                if show_bg { 1.0 } else { 0.0 },
            ],
            inv_h0: [inv_h[0] as f32, inv_h[1] as f32, inv_h[2] as f32, corner_radius],
            inv_h1: [inv_h[3] as f32, inv_h[4] as f32, inv_h[5] as f32, shadow_strength],
            inv_h2: [inv_h[6] as f32, inv_h[7] as f32, inv_h[8] as f32, 0.0],
            card_rect: [
                card.x as f32,
                card.y as f32,
                card.width as f32,
                card.height as f32,
            ],
            video_rect: [
                video_rect.x as f32,
                video_rect.y as f32,
                video_rect.width as f32,
                video_rect.height as f32,
            ],
            frame_info: [header_h as f32, frame_style_f, border_w_scaled, 0.0],
            bg_stop0: [s0[0], s0[1], s0[2], 1.0],
            bg_stop1: [s1[0], s1[1], s1[2], 1.0],
            bg_stop2: [s2[0], s2[1], s2[2], 1.0],
            border_color: [border_rgb[0], border_rgb[1], border_rgb[2], 1.0],
            cursor_info0,
            cursor_info1,
            cursor_info2,
        }
    }

    /// Submits GPU composite + NV12 packing into `readback_bufs[slot]` without blocking.
    pub fn submit_frame(
        &self,
        slot: usize,
        src_nv12: &[u8],
        appearance: &AppearanceConfig,
        scene: &FrameSceneParams,
    ) -> Result<(), String> {
        let y_bytes = (self.decode_width as usize) * (self.decode_height as usize);
        let expected = y_bytes * 3 / 2;
        if src_nv12.len() < expected {
            return Err(format!(
                "源 NV12 帧字节数不足: 期望 {expected}，实际 {}",
                src_nv12.len()
            ));
        }

        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.src_y_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &src_nv12[..y_bytes],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.decode_width),
                rows_per_image: Some(self.decode_height),
            },
            wgpu::Extent3d {
                width: self.decode_width,
                height: self.decode_height,
                depth_or_array_layers: 1,
            },
        );

        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.src_uv_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &src_nv12[y_bytes..expected],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.decode_width),
                rows_per_image: Some(self.decode_height / 2),
            },
            wgpu::Extent3d {
                width: self.decode_width / 2,
                height: self.decode_height / 2,
                depth_or_array_layers: 1,
            },
        );

        let uniforms = self.build_uniforms(appearance, scene, true);
        self.queue
            .write_buffer(&self.scene_uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("export-frame-encoder"),
            });

        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("export-composite-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.out_rgba_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            rp.set_pipeline(&self.render_pipeline);
            rp.set_bind_group(0, &self.render_bind_group, &[]);
            rp.draw(0..3, 0..1);
        }

        {
            let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("export-pack-nv12-pass"),
                timestamp_writes: None,
            });
            cp.set_pipeline(&self.compute_pipeline);
            cp.set_bind_group(0, &self.compute_bind_group, &[]);
            let wg_x = (self.out_width / 4).div_ceil(16);
            let wg_y = (self.out_height / 2).div_ceil(16);
            cp.dispatch_workgroups(wg_x, wg_y, 1);
        }

        encoder.copy_buffer_to_buffer(
            &self.nv12_storage_buf,
            0,
            &self.readback_bufs[slot % READBACK_SLOTS],
            0,
            self.nv12_bytes as u64,
        );

        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    /// Reads back the NV12 frame previously submitted into `readback_bufs[slot]` into `dst`.
    pub fn readback_frame(&self, slot: usize, dst: &mut [u8]) -> Result<(), String> {
        if dst.len() < self.nv12_bytes {
            return Err("NV12 读回目标缓冲容量不足".into());
        }
        let buf = &self.readback_bufs[slot % READBACK_SLOTS];
        let slice = buf.slice(..);
        let (tx, rx) = crossbeam_channel::bounded(1);
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device.poll(wgpu::Maintain::Wait);
        match rx.recv() {
            Ok(Ok(())) => {
                let data = slice.get_mapped_range();
                dst[..self.nv12_bytes].copy_from_slice(&data[..self.nv12_bytes]);
                drop(data);
                buf.unmap();
                Ok(())
            }
            Ok(Err(err)) => Err(format!("GPU 帧读回映射失败: {err}")),
            Err(_) => Err("GPU 帧读回回调通道中断".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::scene_eval::{
        compute_card_homography, project_point_by_homography, CardHomographyParams,
        EvaluatedZoomMotionState,
    };
    use crate::project::schema::{AspectRatioPreset, NormalizedPoint, ZoomMotionType};

    fn make_2d_zoom(scale: f64, focus: NormalizedPoint) -> EvaluatedZoomMotionState {
        EvaluatedZoomMotionState {
            scale,
            focus,
            progress: if scale > 1.0 { 1.0 } else { 0.0 },
            motion_type: ZoomMotionType::TwoD,
            rotate_x: 0.0,
            rotate_y: 0.0,
            rotate_z: 0.0,
            offset_x: 0.0,
            offset_y: 0.0,
        }
    }

    #[test]
    fn scene_uniforms_is_16_byte_aligned() {
        assert_eq!(std::mem::size_of::<SceneUniforms>() % 16, 0);
        assert_eq!(std::mem::size_of::<SceneUniforms>(), 14 * 16);
    }

    #[test]
    fn gpu_compositor_renders_valid_nv12_frame() {
        let comp = GpuExportCompositor::new(640, 360, 640, 360, CursorRenderStyle::System)
            .expect("wgpu adapter should initialize");
        let src_y_len = 640 * 360;
        let mut src_nv12 = vec![128u8; src_y_len * 3 / 2];
        // Bright green-ish source frame in YUV
        src_nv12[..src_y_len].fill(180);
        let appearance = AppearanceConfig {
            background_id: BackgroundPresetId::Ocean,
            show_background: true,
            aspect_ratio: AspectRatioPreset::Ratio16x9,
            padding: 32.0,
            corner_radius: 16.0,
            shadow_intensity: 38.0,
            border_width: 2.0,
            border_color: "#3B82F6".into(),
            frame_style: FrameStyle::Win11,
            tilt_3d: false,
        };
        let scene = FrameSceneParams {
            source_width: 640,
            source_height: 360,
            output_time_sec: 0.5,
            zoom: make_2d_zoom(1.2, NormalizedPoint { x: 0.5, y: 0.5 }),
            cursor: None,
        };

        comp.submit_frame(0, &src_nv12, &appearance, &scene)
            .expect("submit_frame failed");
        let mut out_nv12 = vec![0u8; comp.nv12_frame_bytes()];
        comp.readback_frame(0, &mut out_nv12)
            .expect("readback_frame failed");

        // Verify Y plane values are strictly within BT.709 TV range [16, 235]
        let y_plane = &out_nv12[..src_y_len];
        let uv_plane = &out_nv12[src_y_len..];
        assert!(y_plane.iter().all(|&v| (16..=235).contains(&v)));
        assert!(uv_plane.iter().all(|&v| (16..=240).contains(&v)));
        // Center pixel should be brighter than background corner
        let corner_y = y_plane[0];
        let center_y = y_plane[180 * 640 + 320];
        assert!(center_y > corner_y, "center_y={center_y} corner_y={corner_y}");
    }

    #[test]
    fn gpu_compositor_renders_perspective_3d_corners_matching_homography() {
        let w = 640u32;
        let h = 360u32;
        let comp = GpuExportCompositor::new(w, h, w, h, CursorRenderStyle::System)
            .expect("wgpu adapter should initialize");
        let src_y_len = (w * h) as usize;
        let mut src_nv12 = vec![128u8; src_y_len * 3 / 2];
        // Bright neutral source frame (Y = 220) against dark Ocean background
        src_nv12[..src_y_len].fill(220);

        let appearance = AppearanceConfig {
            background_id: BackgroundPresetId::Ocean,
            show_background: true,
            aspect_ratio: AspectRatioPreset::Ratio16x9,
            padding: 96.0,
            corner_radius: 0.0,
            shadow_intensity: 0.0,
            border_width: 0.0,
            border_color: "#FFFFFF".into(),
            frame_style: FrameStyle::None,
            tilt_3d: false,
        };

        let cases = [
            // Pure 3D perspective at scale = 1.0
            EvaluatedZoomMotionState {
                scale: 1.0,
                focus: NormalizedPoint { x: 0.5, y: 0.5 },
                progress: 1.0,
                motion_type: ZoomMotionType::ThreeD,
                rotate_x: 10.0,
                rotate_y: -16.0,
                rotate_z: 3.0,
                offset_x: 0.0,
                offset_y: 0.0,
            },
            // Strong 3D perspective at scale = 1.8
            EvaluatedZoomMotionState {
                scale: 1.8,
                focus: NormalizedPoint { x: 0.45, y: 0.48 },
                progress: 1.0,
                motion_type: ZoomMotionType::ThreeD,
                rotate_x: 12.0,
                rotate_y: -18.0,
                rotate_z: -4.0,
                offset_x: 0.0,
                offset_y: 0.0,
            },
        ];

        let req_padding = appearance.padding * (w as f64 / REFERENCE_PADDING_WIDTH);
        let card = fit_card_rect(w as f64, h as f64, w as f64, h as f64, req_padding, 0.0);

        for (case_idx, zoom) in cases.into_iter().enumerate() {
            let scene = FrameSceneParams {
                source_width: w,
                source_height: h,
                output_time_sec: 1.0,
                zoom,
                cursor: None,
            };
            comp.submit_frame(case_idx % READBACK_SLOTS, &src_nv12, &appearance, &scene)
                .expect("submit_frame failed");
            let mut out_nv12 = vec![0u8; comp.nv12_frame_bytes()];
            comp.readback_frame(case_idx % READBACK_SLOTS, &mut out_nv12)
                .expect("readback_frame failed");

            let y_plane = &out_nv12[..src_y_len];
            let uv_plane = &out_nv12[src_y_len..];
            assert!(y_plane.iter().all(|&v| (16..=235).contains(&v)));
            assert!(uv_plane.iter().all(|&v| (16..=240).contains(&v)));

            let focus_x = card.x + zoom.focus.x * card.width;
            let focus_y = card.y + zoom.focus.y * card.height;
            let half_w = w as f64 / (2.0 * zoom.scale);
            let half_h = h as f64 / (2.0 * zoom.scale);
            let anchor_x = focus_x.clamp(half_w, w as f64 - half_w);
            let anchor_y = focus_y.clamp(half_h, h as f64 - half_h);

            let forward_h = compute_card_homography(&CardHomographyParams {
                width: w as f64,
                height: h as f64,
                scale: zoom.scale,
                anchor_x,
                anchor_y,
                rotate_x: zoom.rotate_x,
                rotate_y: zoom.rotate_y,
                rotate_z: zoom.rotate_z,
                offset_x: zoom.offset_x,
                offset_y: zoom.offset_y,
            });

            let (cx, cy, _) = project_point_by_homography(
                &forward_h,
                card.x + card.width * 0.5,
                card.y + card.height * 0.5,
            );
            let corners = [
                (card.x, card.y),
                (card.x + card.width, card.y),
                (card.x + card.width, card.y + card.height),
                (card.x, card.y + card.height),
            ];

            let mut verified_corners = 0usize;
            for (px, py) in corners {
                let (ox, oy, ow) = project_point_by_homography(&forward_h, px, py);
                assert!(ow > 0.0);
                let dx = cx - ox;
                let dy = cy - oy;
                let len = dx.hypot(dy).max(1.0);
                let ux = dx / len;
                let uy = dy / len;

                let in_x = (ox + ux * 8.0).round() as i32;
                let in_y = (oy + uy * 8.0).round() as i32;
                let out_x = (ox - ux * 8.0).round() as i32;
                let out_y = (oy - uy * 8.0).round() as i32;

                if in_x >= 0
                    && in_x < w as i32
                    && in_y >= 0
                    && in_y < h as i32
                    && out_x >= 0
                    && out_x < w as i32
                    && out_y >= 0
                    && out_y < h as i32
                {
                    let inside_y = y_plane[(in_y as u32 * w + in_x as u32) as usize];
                    let outside_y = y_plane[(out_y as u32 * w + out_x as u32) as usize];
                    assert!(
                        inside_y > outside_y + 60,
                        "case {case_idx} corner ({ox:.1},{oy:.1}): inside_y={inside_y}, outside_y={outside_y}"
                    );
                    verified_corners += 1;
                }
            }
            if case_idx == 0 {
                assert_eq!(verified_corners, 4, "all 4 corners must be inside canvas at scale=1.0");
            } else {
                // At scale=1.8, verify center of projected card is still bright even if corners clip
                let center_y = y_plane[(cy.clamp(0.0, (h - 1) as f64) as u32 * w
                    + cx.clamp(0.0, (w - 1) as f64) as u32) as usize];
                assert!(center_y > 160, "case 1 projected center_y={center_y}");
            }
        }
    }

    #[test]
    fn gpu_compositor_handles_extreme_perspective_hw_cutoff_safely() {
        let w = 320u32;
        let h = 180u32;
        let comp = GpuExportCompositor::new(w, h, w, h, CursorRenderStyle::System)
            .expect("wgpu adapter should initialize");
        let src_y_len = (w * h) as usize;
        let mut src_nv12 = vec![128u8; src_y_len * 3 / 2];
        src_nv12[..src_y_len].fill(220);

        let appearance = AppearanceConfig {
            background_id: BackgroundPresetId::Ocean,
            show_background: false, // solid black background (Y=16) so any bleed/artifact stands out
            aspect_ratio: AspectRatioPreset::Ratio16x9,
            padding: 0.0,
            corner_radius: 0.0,
            shadow_intensity: 0.0,
            border_width: 0.0,
            border_color: "#FFFFFF".into(),
            frame_style: FrameStyle::None,
            tilt_3d: false,
        };

        // Extreme tilt angle so part of the viewport crosses hw <= 1e-4 behind the projection plane
        let zoom = EvaluatedZoomMotionState {
            scale: 1.0,
            focus: NormalizedPoint { x: 0.5, y: 0.5 },
            progress: 1.0,
            motion_type: ZoomMotionType::ThreeD,
            rotate_x: 82.0,
            rotate_y: 0.0,
            rotate_z: 0.0,
            offset_x: 0.0,
            offset_y: 0.85,
        };

        let card = fit_card_rect(w as f64, h as f64, w as f64, h as f64, 0.0, 0.0);
        let inv_h = compute_inverse_camera_homography(w as f64, h as f64, &appearance, zoom, card, 0.0);

        let mut cutoff_pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let hw = inv_h[6] * (x as f64 + 0.5) + inv_h[7] * (y as f64 + 0.5) + inv_h[8];
                if hw <= 1e-4 {
                    cutoff_pixels.push((x, y));
                }
            }
        }
        assert!(
            !cutoff_pixels.is_empty(),
            "test setup must exercise hw <= 1e-4 pixels"
        );

        let scene = FrameSceneParams {
            source_width: w,
            source_height: h,
            output_time_sec: 0.0,
            zoom,
            cursor: None,
        };
        comp.submit_frame(0, &src_nv12, &appearance, &scene)
            .expect("submit_frame failed");
        let mut out_nv12 = vec![0u8; comp.nv12_frame_bytes()];
        comp.readback_frame(0, &mut out_nv12)
            .expect("readback_frame failed");

        let y_plane = &out_nv12[..src_y_len];
        let uv_plane = &out_nv12[src_y_len..];
        assert!(y_plane.iter().all(|&v| (16..=235).contains(&v)));
        assert!(uv_plane.iter().all(|&v| (16..=240).contains(&v)));

        // Every pixel with hw <= 1e-4 must output pure background (black -> Y == 16)
        for &(x, y) in cutoff_pixels.iter().take(64) {
            let y_val = y_plane[(y * w + x) as usize];
            assert_eq!(
                y_val, 16,
                "cutoff pixel ({x},{y}) expected background Y=16, got {y_val}"
            );
        }
    }
}

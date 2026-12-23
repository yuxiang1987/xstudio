// 6-layer composite fragment shader + 4x2 lock-free NV12 compute packer.

struct SceneUniforms {
    // [out_w, out_h, scale_factor, show_background]
    canvas_info: vec4<f32>,
    // 3x3 inverse homography rows packed in .xyz; .w packs corner_radius / shadow_strength / reserved
    // inv_h0: [h00, h01, h02, corner_radius]
    inv_h0: vec4<f32>,
    // inv_h1: [h10, h11, h12, shadow_strength]
    inv_h1: vec4<f32>,
    // inv_h2: [h20, h21, h22, 0.0]
    inv_h2: vec4<f32>,
    // [card_x, card_y, card_w, card_h]
    card_rect: vec4<f32>,
    // [video_x, video_y, video_w, video_h]
    video_rect: vec4<f32>,
    // [header_h, frame_style (0=none,1=win11,2=browser), border_width_scaled, reserved]
    frame_info: vec4<f32>,
    // background stops RGB
    bg_stop0: vec4<f32>,
    bg_stop1: vec4<f32>,
    bg_stop2: vec4<f32>,
    // border color RGB
    border_color: vec4<f32>,
    // cursor_info0: [cx, cy, opacity, draw_scale]
    cursor_info0: vec4<f32>,
    // cursor_info1: [cos_rot, sin_rot, kind_index (0..4, <0 hidden), click_phase (<0 none)]
    cursor_info1: vec4<f32>,
    // cursor_info2: [click_effect (0=press,1=ring,2=doubleRing,3=halo,4=burst,5=sparks), has_source, 0, 0]
    cursor_info2: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: SceneUniforms;
@group(0) @binding(1) var src_y_tex: texture_2d<f32>;
@group(0) @binding(2) var src_uv_tex: texture_2d<f32>;
@group(0) @binding(3) var cursor_atlas_tex: texture_2d<f32>;
@group(0) @binding(4) var linear_sampler: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var out: VsOut;
    let x = f32((vid << 1u) & 2u);
    let y = f32(vid & 2u);
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    return out;
}

fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let rad = min(r, min(b.x, b.y));
    let q = abs(p) - b + vec2<f32>(rad, rad);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0, 0.0))) - rad;
}

fn sd_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

fn blend_over(dst: vec3<f32>, src: vec3<f32>, alpha: f32) -> vec3<f32> {
    let a = clamp(alpha, 0.0, 1.0);
    return dst * (1.0 - a) + src * a;
}

fn sample_nv12_bt709(uv: vec2<f32>) -> vec3<f32> {
    let y_raw = textureSampleLevel(src_y_tex, linear_sampler, uv, 0.0).r;
    let uv_raw = textureSampleLevel(src_uv_tex, linear_sampler, uv, 0.0).rg;
    // BT.709 TV range (Y: 16..235, UV: 16..240)
    let y = (y_raw - 16.0 / 255.0) * (255.0 / 219.0);
    let cb = (uv_raw.x - 128.0 / 255.0) * (255.0 / 224.0);
    let cr = (uv_raw.y - 128.0 / 255.0) * (255.0 / 224.0);
    let r = y + 1.5748 * cr;
    let g = y - 0.187324 * cb - 0.468124 * cr;
    let b = y + 1.8556 * cb;
    return clamp(vec3<f32>(r, g, b), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn draw_background(pos_px: vec2<f32>) -> vec3<f32> {
    if (u.canvas_info.w < 0.5) {
        return vec3<f32>(0.0, 0.0, 0.0);
    }
    let w = max(u.canvas_info.x, 1.0);
    let h = max(u.canvas_info.y, 1.0);
    // Canvas2D createLinearGradient(0, 0, w, h) projects onto (w, h)
    let t = clamp((pos_px.x * w + pos_px.y * h) / (w * w + h * h), 0.0, 1.0);
    if (t < 0.5) {
        return mix(u.bg_stop0.rgb, u.bg_stop1.rgb, t * 2.0);
    }
    return mix(u.bg_stop1.rgb, u.bg_stop2.rgb, (t - 0.5) * 2.0);
}

fn draw_frame_header(
    p: vec2<f32>,
    card_x: f32,
    card_y: f32,
    card_w: f32,
    header_h: f32,
    frame_style: f32,
    scale_factor: f32,
    aa: f32,
) -> vec3<f32> {
    let is_browser = frame_style > 1.5;
    var col = select(
        vec3<f32>(36.0 / 255.0, 38.0 / 255.0, 46.0 / 255.0),
        vec3<f32>(45.0 / 255.0, 48.0 / 255.0, 58.0 / 255.0),
        is_browser,
    );
    let center_y = card_y + header_h * 0.5;

    if (is_browser) {
        let dot_r = max(2.0, 4.0 * scale_factor);
        let dot_gap = 14.0 * scale_factor;
        let start_x = card_x + 16.0 * scale_factor;
        let d0 = length(p - vec2<f32>(start_x, center_y)) - dot_r;
        let d1 = length(p - vec2<f32>(start_x + dot_gap, center_y)) - dot_r;
        let d2 = length(p - vec2<f32>(start_x + 2.0 * dot_gap, center_y)) - dot_r;
        col = blend_over(col, vec3<f32>(1.0, 95.0 / 255.0, 86.0 / 255.0), 1.0 - smoothstep(-aa, aa, d0));
        col = blend_over(col, vec3<f32>(1.0, 189.0 / 255.0, 46.0 / 255.0), 1.0 - smoothstep(-aa, aa, d1));
        col = blend_over(col, vec3<f32>(39.0 / 255.0, 201.0 / 255.0, 63.0 / 255.0), 1.0 - smoothstep(-aa, aa, d2));

        let bar_w = min(card_w * 0.44, 280.0 * scale_factor);
        let bar_h = max(4.0, header_h * 0.52);
        let bar_center = vec2<f32>(card_x + card_w * 0.5, center_y);
        let d_bar = sd_rounded_box(p - bar_center, vec2<f32>(bar_w * 0.5, bar_h * 0.5), bar_h * 0.5);
        col = blend_over(col, vec3<f32>(1.0, 1.0, 1.0), 0.1 * (1.0 - smoothstep(-aa, aa, d_bar)));
        let stroke_w = max(1.0, scale_factor) * 0.5;
        let d_stroke = abs(d_bar) - stroke_w;
        col = blend_over(col, vec3<f32>(1.0, 1.0, 1.0), 0.08 * (1.0 - smoothstep(-aa, aa, d_stroke)));
    } else {
        // Win11 titlebar
        let pill_w = min(card_w * 0.24, 140.0 * scale_factor);
        let pill_h = max(3.0, 6.0 * scale_factor);
        if (pill_w > 12.0 * scale_factor) {
            let pill_center = vec2<f32>(card_x + 16.0 * scale_factor + pill_w * 0.5, center_y);
            let d_pill = sd_rounded_box(p - pill_center, vec2<f32>(pill_w * 0.5, pill_h * 0.5), pill_h * 0.5);
            col = blend_over(col, vec3<f32>(1.0, 1.0, 1.0), 0.18 * (1.0 - smoothstep(-aa, aa, d_pill)));
        }

        let icon_size = min(9.0 * scale_factor, header_h * 0.34);
        let half = icon_size * 0.5;
        let step_x = 28.0 * scale_factor;
        let close_cx = card_x + card_w - 20.0 * scale_factor;
        let max_cx = close_cx - step_x;
        let min_cx = max_cx - step_x;
        let lw = max(1.0, 1.35 * scale_factor) * 0.5;

        let d_min = sd_segment(p, vec2<f32>(min_cx - half, center_y), vec2<f32>(min_cx + half, center_y)) - lw;
        let d_max = abs(sd_rounded_box(p - vec2<f32>(max_cx, center_y), vec2<f32>(half, half), 0.0)) - lw;
        let d_c1 = sd_segment(p, vec2<f32>(close_cx - half, center_y - half), vec2<f32>(close_cx + half, center_y + half)) - lw;
        let d_c2 = sd_segment(p, vec2<f32>(close_cx + half, center_y - half), vec2<f32>(close_cx - half, center_y + half)) - lw;
        let d_glyph = min(min(d_min, d_max), min(d_c1, d_c2));
        col = blend_over(col, vec3<f32>(1.0, 1.0, 1.0), 0.68 * (1.0 - smoothstep(-aa, aa, d_glyph)));
    }

    let border_h = max(1.0, scale_factor);
    if (p.y >= card_y + header_h - border_h) {
        col = blend_over(col, vec3<f32>(1.0, 1.0, 1.0), 0.08);
    }
    return col;
}

fn apply_click_effect(
    base_col: vec3<f32>,
    p: vec2<f32>,
    cpos: vec2<f32>,
    phase: f32,
    opacity: f32,
    effect: f32,
    scale_factor: f32,
    aa: f32,
) -> vec3<f32> {
    if (effect < 0.5) {
        return base_col;
    }
    let fade = clamp(opacity * (1.0 - phase), 0.0, 1.0);
    if (fade <= 0.001) {
        return base_col;
    }
    var col = base_col;
    let dist = length(p - cpos);

    if (effect < 1.5) {
        // ring
        let r = (10.0 + phase * 34.0) * scale_factor;
        let lw = max(1.5, 2.8 * scale_factor) * 0.5;
        let d = abs(dist - r) - lw;
        let a = clamp(fade * 0.85, 0.0, 1.0) * (1.0 - smoothstep(-aa, aa, d));
        col = blend_over(col, vec3<f32>(218.0 / 255.0, 122.0 / 255.0, 82.0 / 255.0), a);
    } else if (effect < 2.5) {
        // doubleRing
        let r1 = (9.0 + phase * 34.0) * scale_factor;
        let lw1 = max(1.4, 2.4 * scale_factor) * 0.5;
        let d1 = abs(dist - r1) - lw1;
        let a1 = clamp(fade * 0.88, 0.0, 1.0) * (1.0 - smoothstep(-aa, aa, d1));
        col = blend_over(col, vec3<f32>(242.0 / 255.0, 145.0 / 255.0, 102.0 / 255.0), a1);
        if (phase > 0.14) {
            let p2 = clamp((phase - 0.14) / 0.86, 0.0, 1.0);
            let r2 = (8.0 + p2 * 36.0) * scale_factor;
            let lw2 = max(1.1, 1.8 * scale_factor) * 0.5;
            let d2 = abs(dist - r2) - lw2;
            let a2 = clamp(opacity * (1.0 - p2) * 0.72, 0.0, 1.0) * (1.0 - smoothstep(-aa, aa, d2));
            col = blend_over(col, vec3<f32>(250.0 / 255.0, 250.0 / 255.0, 249.0 / 255.0), a2);
        }
    } else if (effect < 3.5) {
        // halo
        let r = (12.0 + phase * 24.0) * scale_factor;
        let a = clamp(fade * 0.52, 0.0, 1.0) * (1.0 - smoothstep(-aa, aa, dist - r));
        col = blend_over(col, vec3<f32>(242.0 / 255.0, 145.0 / 255.0, 102.0 / 255.0), a);
    } else if (effect < 4.5) {
        // burst (8 rays)
        let inner_r = (8.0 + phase * 10.0) * scale_factor;
        let outer_r = (16.0 + phase * 24.0) * scale_factor;
        let lw = max(1.5, 2.4 * scale_factor) * 0.5;
        var min_d = 1e6;
        for (var i = 0; i < 8; i = i + 1) {
            let ang = f32(i) * 0.78539816 + phase * 0.25;
            let dir = vec2<f32>(cos(ang), sin(ang));
            let d = sd_segment(p, cpos + dir * inner_r, cpos + dir * outer_r) - lw;
            min_d = min(min_d, d);
        }
        let a = clamp(fade * 0.92, 0.0, 1.0) * (1.0 - smoothstep(-aa, aa, min_d));
        col = blend_over(col, vec3<f32>(251.0 / 255.0, 191.0 / 255.0, 36.0 / 255.0), a);
    } else {
        // sparks (6 colored dots)
        var angles = array<f32, 6>(0.2, 1.15, 2.2, 3.15, 4.25, 5.35);
        var colors = array<vec3<f32>, 6>(
            vec3<f32>(242.0 / 255.0, 145.0 / 255.0, 102.0 / 255.0),
            vec3<f32>(96.0 / 255.0, 165.0 / 255.0, 250.0 / 255.0),
            vec3<f32>(251.0 / 255.0, 191.0 / 255.0, 36.0 / 255.0),
            vec3<f32>(52.0 / 255.0, 211.0 / 255.0, 153.0 / 255.0),
            vec3<f32>(244.0 / 255.0, 114.0 / 255.0, 182.0 / 255.0),
            vec3<f32>(167.0 / 255.0, 139.0 / 255.0, 250.0 / 255.0),
        );
        let alpha_base = clamp(fade * 0.95, 0.0, 1.0);
        for (var i = 0; i < 6; i = i + 1) {
            let ang = angles[i];
            let d_off = (8.0 + phase * (28.0 + f32(i % 3) * 6.0)) * scale_factor;
            let dot_r = max(1.4, (3.2 - phase * 1.4) * scale_factor);
            let center = cpos + vec2<f32>(cos(ang), sin(ang)) * d_off;
            let d = length(p - center) - dot_r;
            col = blend_over(col, colors[i], alpha_base * (1.0 - smoothstep(-aa, aa, d)));
        }
    }
    return col;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let pos_px = in.pos.xy;
    let scale_factor = u.canvas_info.z;

    // Layer 1: background
    var col = draw_background(pos_px);

    // Layer 2: 3x3 inverse homography perspective division -> card-space coordinate p
    // Evaluate fwidth(p) in uniform control flow BEFORE any non-uniform branch (if hw <= 1e-4).
    let pos_h = vec3<f32>(pos_px, 1.0);
    let hw = dot(u.inv_h2.xyz, pos_h);
    let safe_hw = select(1.0, hw, hw > 1e-4);
    let p = vec2<f32>(
        dot(u.inv_h0.xyz, pos_h),
        dot(u.inv_h1.xyz, pos_h),
    ) / safe_hw;
    let dp = fwidth(p);
    let aa = clamp(max(dp.x, dp.y) * 0.75, 0.5, 4.0);

    if (hw <= 1e-4) {
        return vec4<f32>(col, 1.0);
    }

    let card_x = u.card_rect.x;
    let card_y = u.card_rect.y;
    let card_w = u.card_rect.z;
    let card_h = u.card_rect.w;
    let card_center = vec2<f32>(card_x + card_w * 0.5, card_y + card_h * 0.5);
    let card_half = vec2<f32>(card_w * 0.5, card_h * 0.5);
    let corner_r = u.inv_h0.w;
    let shadow_strength = u.inv_h1.w;

    // Layer 3a: analytic rounded card shadow
    if (shadow_strength > 0.001 && card_w > 0.0 && card_h > 0.0) {
        let shadow_blur = max(1.0, 42.0 * shadow_strength * scale_factor);
        let shadow_off_y = 18.0 * shadow_strength * scale_factor;
        let sd_shadow = sd_rounded_box(
            p - vec2<f32>(card_center.x, card_center.y + shadow_off_y),
            card_half,
            corner_r,
        );
        // Smooth Gaussian-like falloff matching Canvas2D shadowBlur
        let sigma = shadow_blur * 0.55;
        let t = clamp((sd_shadow + sigma * 0.5) / (sigma * 2.2), 0.0, 1.0);
        let falloff = (1.0 - t) * (1.0 - t) * (1.0 - smoothstep(-sigma, sigma * 1.8, sd_shadow));
        let shadow_alpha = 0.48 * shadow_strength * falloff;
        col = blend_over(col, vec3<f32>(0.0, 0.0, 0.0), shadow_alpha);
    }

    // Layer 3b + 4 + 5: rounded card interior
    let sd_card = sd_rounded_box(p - card_center, card_half, corner_r);
    let card_mask = 1.0 - smoothstep(-aa, aa, sd_card);
    if (card_mask > 0.001) {
        let header_h = u.frame_info.x;
        let frame_style = u.frame_info.y;
        var card_col = vec3<f32>(11.0 / 255.0, 15.0 / 255.0, 23.0 / 255.0);

        if (header_h > 0.0 && p.y < card_y + header_h) {
            card_col = draw_frame_header(p, card_x, card_y, card_w, header_h, frame_style, scale_factor, aa);
        } else if (u.cursor_info2.y > 0.5) {
            let vx = u.video_rect.x;
            let vy = u.video_rect.y;
            let vw = u.video_rect.z;
            let vh = u.video_rect.w;
            if (vw > 0.0 && vh > 0.0 && p.x >= vx && p.x <= vx + vw && p.y >= vy && p.y <= vy + vh) {
                let uv = clamp(vec2<f32>((p.x - vx) / vw, (p.y - vy) / vh), vec2<f32>(0.0), vec2<f32>(1.0));
                card_col = sample_nv12_bt709(uv);
            }
        }

        // Optional inner border clipped inside rounded card contour
        let border_w = u.frame_info.z;
        if (border_w > 0.001) {
            let border_mask = 1.0 - smoothstep(border_w - aa, border_w + aa, -sd_card);
            card_col = blend_over(card_col, u.border_color.rgb, border_mask);
        }

        col = blend_over(col, card_col, card_mask);
    }

    // Layer 6: click effect + vector cursor atlas
    let cursor_opacity = u.cursor_info0.z;
    let kind_idx = u.cursor_info1.z;
    if (cursor_opacity > 0.001 && kind_idx >= 0.0) {
        let cpos = u.cursor_info0.xy;
        let click_phase = u.cursor_info1.w;
        if (click_phase >= 0.0 && click_phase <= 1.0) {
            col = apply_click_effect(
                col,
                p,
                cpos,
                click_phase,
                cursor_opacity,
                u.cursor_info2.x,
                scale_factor,
                aa,
            );
        }

        let draw_scale = max(0.05, u.cursor_info0.w);
        let d = (p - cpos) / draw_scale;
        let cos_r = u.cursor_info1.x;
        let sin_r = u.cursor_info1.y;
        // Inverse rotation by -rotation_radians
        let local = vec2<f32>(
            d.x * cos_r + d.y * sin_r,
            -d.x * sin_r + d.y * cos_r,
        );
        // Atlas cell covers logical coordinates [-24, 24] -> [0, 1] inside 128x128 cell
        let cell_uv = (local + vec2<f32>(24.0, 24.0)) / 48.0;
        if (cell_uv.x >= 0.0 && cell_uv.x <= 1.0 && cell_uv.y >= 0.0 && cell_uv.y <= 1.0) {
            let atlas_u = (floor(kind_idx + 0.5) + cell_uv.x) / 5.0;
            let sample_c = textureSampleLevel(cursor_atlas_tex, linear_sampler, vec2<f32>(atlas_u, cell_uv.y), 0.0);
            let a = sample_c.a * cursor_opacity;
            // tiny-skia outputs premultiplied alpha; unpremultiply safely for blend_over
            if (a > 0.001) {
                let rgb = clamp(sample_c.rgb / max(sample_c.a, 1e-4), vec3<f32>(0.0), vec3<f32>(1.0));
                col = blend_over(col, rgb, a);
            }
        }
    }

    return vec4<f32>(col, 1.0);
}

// ---------- Pass 2: 4x2 lock-free RGBA -> NV12 (BT.709 TV range) Compute Shader ----------

struct PackUniforms {
    width: u32,
    height: u32,
    _pad0: u32,
    _pad1: u32,
};

@group(0) @binding(0) var<uniform> pack_u: PackUniforms;
@group(0) @binding(1) var in_rgba_tex: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> out_nv12: array<u32>;

fn rgb_to_y709(c: vec3<f32>) -> u32 {
    let y = 16.0 + 219.0 * (0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b);
    return u32(clamp(round(y), 16.0, 235.0));
}

fn rgb_to_u709(c: vec3<f32>) -> u32 {
    let u_val = 128.0 + 224.0 * (-0.114572 * c.r - 0.385428 * c.g + 0.5 * c.b);
    return u32(clamp(round(u_val), 16.0, 240.0));
}

fn rgb_to_v709(c: vec3<f32>) -> u32 {
    let v_val = 128.0 + 224.0 * (0.5 * c.r - 0.454153 * c.g - 0.045847 * c.b);
    return u32(clamp(round(v_val), 16.0, 240.0));
}

@compute @workgroup_size(16, 16, 1)
fn cs_pack_nv12(@builtin(global_invocation_id) gid: vec3<u32>) {
    let bx = gid.x;
    let by = gid.y;
    let blocks_x = pack_u.width >> 2u;
    let blocks_y = pack_u.height >> 1u;
    if (bx >= blocks_x || by >= blocks_y) {
        return;
    }

    let x0 = bx << 2u;
    let y0 = by << 1u;

    let c00 = textureLoad(in_rgba_tex, vec2<i32>(i32(x0 + 0u), i32(y0)), 0).rgb;
    let c10 = textureLoad(in_rgba_tex, vec2<i32>(i32(x0 + 1u), i32(y0)), 0).rgb;
    let c20 = textureLoad(in_rgba_tex, vec2<i32>(i32(x0 + 2u), i32(y0)), 0).rgb;
    let c30 = textureLoad(in_rgba_tex, vec2<i32>(i32(x0 + 3u), i32(y0)), 0).rgb;

    let c01 = textureLoad(in_rgba_tex, vec2<i32>(i32(x0 + 0u), i32(y0 + 1u)), 0).rgb;
    let c11 = textureLoad(in_rgba_tex, vec2<i32>(i32(x0 + 1u), i32(y0 + 1u)), 0).rgb;
    let c21 = textureLoad(in_rgba_tex, vec2<i32>(i32(x0 + 2u), i32(y0 + 1u)), 0).rgb;
    let c31 = textureLoad(in_rgba_tex, vec2<i32>(i32(x0 + 3u), i32(y0 + 1u)), 0).rgb;

    let y_row0 = rgb_to_y709(c00)
        | (rgb_to_y709(c10) << 8u)
        | (rgb_to_y709(c20) << 16u)
        | (rgb_to_y709(c30) << 24u);
    let y_row1 = rgb_to_y709(c01)
        | (rgb_to_y709(c11) << 8u)
        | (rgb_to_y709(c21) << 16u)
        | (rgb_to_y709(c31) << 24u);

    let y_idx0 = y0 * blocks_x + bx;
    let y_idx1 = (y0 + 1u) * blocks_x + bx;
    out_nv12[y_idx0] = y_row0;
    out_nv12[y_idx1] = y_row1;

    let avg0 = (c00 + c10 + c01 + c11) * 0.25;
    let avg1 = (c20 + c30 + c21 + c31) * 0.25;
    let uv_word = rgb_to_u709(avg0)
        | (rgb_to_v709(avg0) << 8u)
        | (rgb_to_u709(avg1) << 16u)
        | (rgb_to_v709(avg1) << 24u);

    let uv_base_words = (pack_u.width * pack_u.height) >> 2u;
    out_nv12[uv_base_words + by * blocks_x + bx] = uv_word;
}

//! Rust-native scene evaluator mirroring `src/core/timelineOps.ts`,
//! `src/core/pointerTrack.ts`, `src/core/zoomInterpolator.ts`, and layout math from
//! `src/renderer/compositeRenderer.ts`.

use std::collections::HashMap;

use crate::project::schema::{
    AppearanceConfig, CursorClickEffect, CursorConfig, CursorKind, CursorRenderStyle, FrameStyle,
    Motion3DIntensity, Motion3DTiltPreset, NormalizedPoint, PointerEventKind, PointerEventRecord,
    PointerTrackFile, TimelineClip, ZoomClip, ZoomEasing, ZoomFocusMode, ZoomMotionType,
};

pub const MAXIMUM_CONTINUOUS_INPUT_GAP: f64 = 0.12;
pub const MAXIMUM_SLOW_MOVE_GAP: f64 = 0.5;
pub const MAXIMUM_SLOW_MOVE_DISTANCE: f64 = 0.03;
pub const POINTER_SAMPLE_RATE_HZ: f64 = 240.0;
pub const CLICK_ANCHOR_HALF_WINDOW: f64 = 0.18;
pub const CUT_BRIDGE_HALF_WINDOW: f64 = 0.09;
pub const CLICK_RIPPLE_DURATION: f64 = 0.42;
pub const MAX_CURSOR_TILT_RADIANS: f64 = 9.0 * std::f64::consts::PI / 180.0;
pub const IDLE_HIDE_DELAY_SEC: f64 = 2.0;
pub const IDLE_MOVE_DEADZONE: f64 = 0.003;
pub const IDLE_FADE_OUT_SEC: f64 = 0.2;
pub const IDLE_FADE_IN_SEC: f64 = 0.12;

const MAX_SPRING_INTEGRATION_DT: f64 = 0.05;
const TIMESTAMP_EPSILON: f64 = 1e-9;
const PRESSED_SCALE: f64 = 0.86;
const PRESS_DOWN_DURATION_SEC: f64 = 0.06;
const PRESS_UP_DURATION_SEC: f64 = 0.14;
const TILT_SHORT_WINDOW_SEC: f64 = 0.08;
const TILT_LONG_WINDOW_SEC: f64 = 0.16;
const TILT_CROSS_GAIN: f64 = 0.12;

pub const REFERENCE_SHORT_EDGE: f64 = 720.0;
pub const REFERENCE_PADDING_WIDTH: f64 = 1280.0;
pub const MIN_VISIBLE_CARD_EDGE_RATIO: f64 = 0.2;
pub const MAX_BORDER_WIDTH: f64 = 24.0;
pub const CURSOR_VISIBILITY_EPSILON: f64 = 0.001;

const MAX_ZOOM_TRANSITION_RATIO: f64 = 0.45;
const SPRING_DAMPING_RATIO: f64 = 0.96;
const SPRING_OMEGA: f64 = 10.0;

pub const MIN_ZOOM_SCALE: f64 = 1.0;
pub const MAX_ZOOM_SCALE: f64 = 4.0;
pub const PERSPECTIVE_FOCAL_FACTOR: f64 = 1.65;
pub const MAX_CUSTOM_ROTATE_X_DEG: f64 = 25.0;
pub const MAX_CUSTOM_ROTATE_Y_DEG: f64 = 25.0;
pub const MAX_CUSTOM_ROTATE_Z_DEG: f64 = 15.0;
pub const MAX_MANUAL_OFFSET: f64 = 0.35;

const TILT_AUTO_RX_SLOPE: f64 = 0.72;
const TILT_AUTO_RX_BIAS: f64 = 0.14;
const TILT_AUTO_RY_SLOPE: f64 = 0.85;
const TILT_AUTO_RY_BIAS: f64 = 0.22;
const TILT_AUTO_RZ_SLOPE: f64 = 0.12;
const DETERMINANT_EPSILON: f64 = 1e-12;
const DEG_TO_RAD: f64 = std::f64::consts::PI / 180.0;

#[inline]
fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.max(min).min(max)
}

#[inline]
fn ease_out_cubic(u: f64) -> f64 {
    let t = clamp(u, 0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

#[inline]
pub fn quintic_smoother_step(u: f64) -> f64 {
    let t = clamp(u, 0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn is_button_event(kind: PointerEventKind) -> bool {
    matches!(
        kind,
        PointerEventKind::LeftClick
            | PointerEventKind::RightClick
            | PointerEventKind::LeftUp
            | PointerEventKind::RightUp
    )
}

#[inline]
fn is_click_event(kind: PointerEventKind) -> bool {
    matches!(kind, PointerEventKind::LeftClick | PointerEventKind::RightClick)
}

#[derive(Debug, Clone, Copy)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone)]
pub struct TimelineSegment {
    pub source_start: f64,
    pub source_end: f64,
    pub output_start: f64,
    pub output_end: f64,
    pub duration: f64,
}

#[derive(Debug, Clone)]
pub struct TimelineMap {
    pub segments: Vec<TimelineSegment>,
    pub total_duration: f64,
}

impl TimelineMap {
    pub fn new(clips: &[TimelineClip]) -> Self {
        let mut segments = Vec::with_capacity(clips.len());
        let mut cursor = 0.0;
        for clip in clips {
            let duration = (clip.source_end - clip.source_start).max(0.0);
            if duration <= 0.0 {
                continue;
            }
            segments.push(TimelineSegment {
                source_start: clip.source_start,
                source_end: clip.source_end,
                output_start: cursor,
                output_end: cursor + duration,
                duration,
            });
            cursor += duration;
        }
        Self {
            segments,
            total_duration: cursor,
        }
    }

    pub fn find_segment_index_at_output(&self, output_time: f64) -> Option<usize> {
        let count = self.segments.len();
        if count == 0 {
            return None;
        }
        let clamped = clamp(
            output_time,
            self.segments[0].output_start,
            self.segments[count - 1].output_end,
        );
        let mut low = 0usize;
        let mut high = count - 1;
        while low <= high {
            let mid = (low + high) / 2;
            let seg = &self.segments[mid];
            if clamped < seg.output_start {
                if mid == 0 {
                    return Some(0);
                }
                high = mid - 1;
            } else if clamped >= seg.output_end && mid < count - 1 {
                low = mid + 1;
            } else {
                return Some(mid);
            }
        }
        Some(count - 1)
    }
}

#[derive(Debug, Clone, Copy)]
struct SpringParams {
    mass: f64,
    stiffness: f64,
    damping: f64,
}

fn derive_spring_params(smoothness: f64) -> SpringParams {
    let quantized = (clamp(smoothness, 0.0, 1.0) * 20.0).round() / 20.0;
    let mass = 1.0;
    let stiffness = 1200.0 - quantized * 1040.0;
    let damping = 2.0 * (mass * stiffness).sqrt() * 0.98;
    SpringParams {
        mass,
        stiffness,
        damping,
    }
}

#[derive(Debug, Clone, Copy)]
struct RawSample {
    position: NormalizedPoint,
    in_bounds: bool,
    cursor_kind: CursorKind,
}

#[derive(Debug, Clone, Copy)]
struct ClickAnchor {
    time: f64,
    location: NormalizedPoint,
    grid_index: usize,
}

struct BakedPointerTrack {
    times: Vec<f64>,
    xs: Vec<f64>,
    ys: Vec<f64>,
}

#[derive(Debug, Clone, Copy)]
struct IdleFadeSegment {
    start_time: f64,
    start_opacity: f64,
    target_opacity: f64,
    duration: f64,
}

#[derive(Debug, Clone, Copy)]
struct PressMotionSegment {
    start_time: f64,
    start_scale: f64,
    target_scale: f64,
    duration: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct PointerEvaluation {
    pub position: NormalizedPoint,
    pub in_bounds: bool,
    pub cursor_kind: CursorKind,
    pub opacity: f64,
    pub rotation_radians: f64,
    pub press_scale: f64,
    pub click_phase: Option<f64>,
}

fn find_first_event_index_at_or_after(events: &[PointerEventRecord], time: f64) -> usize {
    let mut low = 0usize;
    let mut high = events.len();
    while low < high {
        let mid = (low + high) / 2;
        if events[mid].time >= time {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    low
}

fn find_last_event_index_at_or_before(events: &[PointerEventRecord], time: f64) -> Option<usize> {
    if events.is_empty() {
        return None;
    }
    let mut low = 0usize;
    let mut high = events.len() - 1;
    let mut answer = None;
    while low <= high {
        let mid = (low + high) / 2;
        if events[mid].time <= time {
            answer = Some(mid);
            low = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            high = mid - 1;
        }
    }
    answer
}

fn find_last_time_index_at_or_before(times: &[f64], time: f64) -> usize {
    let mut low = 0usize;
    let mut high = times.len() - 1;
    let mut answer = 0usize;
    while low <= high {
        let mid = (low + high) / 2;
        if times[mid] <= time {
            answer = mid;
            low = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            high = mid - 1;
        }
    }
    answer
}

fn forward_spring_pass(times: &[f64], target: &[f64], params: SpringParams) -> Vec<f64> {
    let n = times.len();
    let mut output = vec![0.0; n];
    if n == 0 {
        return output;
    }
    let mut pos = target[0];
    let mut vel = 0.0;
    output[0] = pos;
    for i in 1..n {
        let dt = (times[i] - times[i - 1])
            .max(0.0)
            .min(MAX_SPRING_INTEGRATION_DT);
        if dt > 0.0 {
            let acc = (params.stiffness * (target[i] - pos) - params.damping * vel) / params.mass;
            vel += acc * dt;
            pos += vel * dt;
        }
        output[i] = pos;
    }
    output
}

fn reverse_spring_pass(times: &[f64], forward: &[f64], params: SpringParams) -> Vec<f64> {
    let n = times.len();
    let mut output = vec![0.0; n];
    if n == 0 {
        return output;
    }
    let mut pos = forward[n - 1];
    let mut vel = 0.0;
    output[n - 1] = pos;
    if n >= 2 {
        for i in (0..=(n - 2)).rev() {
            let dt = (times[i + 1] - times[i])
                .max(0.0)
                .min(MAX_SPRING_INTEGRATION_DT);
            if dt > 0.0 {
                let acc =
                    (params.stiffness * (forward[i] - pos) - params.damping * vel) / params.mass;
                vel += acc * dt;
                pos += vel * dt;
            }
            output[i] = pos;
        }
    }
    output
}

fn is_discontinuous_cut(prev: &TimelineSegment, next: &TimelineSegment) -> bool {
    (next.source_start - prev.source_end).abs() > TIMESTAMP_EPSILON
}

fn compute_cut_bridge_half_window(
    segments: &[TimelineSegment],
    left_idx: usize,
    right_idx: usize,
) -> f64 {
    let prev = &segments[left_idx];
    let next = &segments[right_idx];
    let prev_has_left_cut = left_idx > 0 && is_discontinuous_cut(&segments[left_idx - 1], prev);
    let next_has_right_cut =
        right_idx + 1 < segments.len() && is_discontinuous_cut(next, &segments[right_idx + 1]);
    let prev_available = if prev_has_left_cut {
        prev.duration * 0.5
    } else {
        prev.duration
    };
    let next_available = if next_has_right_cut {
        next.duration * 0.5
    } else {
        next.duration
    };
    CUT_BRIDGE_HALF_WINDOW
        .min(prev_available)
        .min(next_available)
}

pub struct PointerTrackEngine {
    events: Vec<PointerEventRecord>,
    clicks: Vec<PointerEventRecord>,
    button_events: Vec<PointerEventRecord>,
    baked: Option<BakedPointerTrack>,
    idle_segments: Vec<IdleFadeSegment>,
    segment_press_cache: HashMap<(u64, u64), Vec<PressMotionSegment>>,
}

impl PointerTrackEngine {
    pub fn new(track_file: &PointerTrackFile, smoothness: f64) -> Self {
        let mut events = track_file.events.clone();
        events.sort_by(|a, b| a.time.total_cmp(&b.time));

        let mut clicks: Vec<PointerEventRecord> = Vec::new();
        let mut button_events: Vec<PointerEventRecord> = Vec::new();
        for ev in &events {
            if is_button_event(ev.kind) {
                button_events.push(ev.clone());
            }
            if is_click_event(ev.kind) {
                if let Some(prev) = clicks.last_mut() {
                    if (ev.time - prev.time).abs() <= TIMESTAMP_EPSILON {
                        *prev = ev.clone();
                        continue;
                    }
                }
                clicks.push(ev.clone());
            }
        }

        let mut engine = Self {
            events,
            clicks,
            button_events,
            baked: None,
            idle_segments: Vec::new(),
            segment_press_cache: HashMap::new(),
        };
        if !engine.events.is_empty() {
            let params = derive_spring_params(smoothness);
            engine.baked = Some(engine.bake_track(params));
            engine.idle_segments = engine.build_idle_segments();
        }
        engine
    }

    fn sample_raw(&self, time: f64) -> RawSample {
        let count = self.events.len();
        if count == 0 {
            return RawSample {
                position: NormalizedPoint { x: 0.5, y: 0.5 },
                in_bounds: false,
                cursor_kind: CursorKind::Arrow,
            };
        }
        if time <= self.events[0].time {
            let first = &self.events[0];
            return RawSample {
                position: first.location,
                in_bounds: first.in_bounds,
                cursor_kind: first.cursor_kind.unwrap_or(CursorKind::Arrow),
            };
        }
        if time >= self.events[count - 1].time {
            let last = &self.events[count - 1];
            return RawSample {
                position: last.location,
                in_bounds: last.in_bounds,
                cursor_kind: last.cursor_kind.unwrap_or(CursorKind::Arrow),
            };
        }

        let lower_idx = find_last_event_index_at_or_before(&self.events, time).unwrap_or(0);
        let lower = &self.events[lower_idx];
        let upper = &self.events[lower_idx + 1];

        if time == lower.time {
            return RawSample {
                position: lower.location,
                in_bounds: lower.in_bounds,
                cursor_kind: lower.cursor_kind.unwrap_or(CursorKind::Arrow),
            };
        }
        if time == upper.time {
            return RawSample {
                position: upper.location,
                in_bounds: upper.in_bounds,
                cursor_kind: upper.cursor_kind.unwrap_or(CursorKind::Arrow),
            };
        }

        let gap = upper.time - lower.time;
        let dx = upper.location.x - lower.location.x;
        let dy = upper.location.y - lower.location.y;
        let distance = dx.hypot(dy);
        let is_continuous = gap <= MAXIMUM_CONTINUOUS_INPUT_GAP
            || (gap <= MAXIMUM_SLOW_MOVE_GAP && distance <= MAXIMUM_SLOW_MOVE_DISTANCE);

        if !is_continuous {
            return RawSample {
                position: lower.location,
                in_bounds: lower.in_bounds,
                cursor_kind: lower.cursor_kind.unwrap_or(CursorKind::Arrow),
            };
        }

        let alpha = if gap > 0.0 {
            (time - lower.time) / gap
        } else {
            0.0
        };
        RawSample {
            position: NormalizedPoint {
                x: lower.location.x + dx * alpha,
                y: lower.location.y + dy * alpha,
            },
            in_bounds: lower.in_bounds,
            cursor_kind: lower.cursor_kind.unwrap_or(CursorKind::Arrow),
        }
    }

    fn bake_track(&self, params: SpringParams) -> BakedPointerTrack {
        let start_time = self.events[0].time;
        let end_time = self.events[self.events.len() - 1].time;
        let step = 1.0 / POINTER_SAMPLE_RATE_HZ;
        let grid_count = if end_time > start_time {
            ((end_time - start_time) * POINTER_SAMPLE_RATE_HZ).floor() as usize + 1
        } else {
            1
        };

        let mut merged_times: Vec<f64> = Vec::with_capacity(grid_count + self.clicks.len() + 2);
        let mut click_anchors: Vec<ClickAnchor> = Vec::with_capacity(self.clicks.len());
        let mut grid_index = 0usize;
        let mut click_index = 0usize;

        let push_time = |times: &mut Vec<f64>,
                         anchors: &mut Vec<ClickAnchor>,
                         t: f64,
                         click_ev: Option<&PointerEventRecord>| {
            if let Some(&last_t) = times.last() {
                let last_idx = times.len() - 1;
                if (t - last_t).abs() <= TIMESTAMP_EPSILON {
                    if let Some(ev) = click_ev {
                        times[last_idx] = ev.time;
                        anchors.push(ClickAnchor {
                            time: ev.time,
                            location: ev.location,
                            grid_index: last_idx,
                        });
                    }
                    return;
                }
            }
            let next_idx = times.len();
            times.push(t);
            if let Some(ev) = click_ev {
                anchors.push(ClickAnchor {
                    time: ev.time,
                    location: ev.location,
                    grid_index: next_idx,
                });
            }
        };

        while grid_index < grid_count || click_index < self.clicks.len() {
            let grid_time = if grid_index < grid_count {
                start_time + (grid_index as f64) * step
            } else {
                f64::INFINITY
            };
            let click_ev = self.clicks.get(click_index);
            let click_time = click_ev.map_or(f64::INFINITY, |e| e.time);

            if let Some(ev) = click_ev {
                if (grid_time - click_time).abs() <= TIMESTAMP_EPSILON {
                    push_time(&mut merged_times, &mut click_anchors, ev.time, Some(ev));
                    grid_index += 1;
                    click_index += 1;
                    continue;
                }
                if click_time < grid_time {
                    push_time(&mut merged_times, &mut click_anchors, ev.time, Some(ev));
                    click_index += 1;
                    continue;
                }
            }
            push_time(&mut merged_times, &mut click_anchors, grid_time, None);
            grid_index += 1;
        }

        if merged_times.is_empty()
            || end_time - *merged_times.last().unwrap_or(&0.0) > TIMESTAMP_EPSILON
        {
            push_time(&mut merged_times, &mut click_anchors, end_time, None);
        }

        let n = merged_times.len();
        let mut raw_xs = Vec::with_capacity(n);
        let mut raw_ys = Vec::with_capacity(n);
        for &t in &merged_times {
            let s = self.sample_raw(t);
            raw_xs.push(s.position.x);
            raw_ys.push(s.position.y);
        }

        let forward_xs = forward_spring_pass(&merged_times, &raw_xs, params);
        let forward_ys = forward_spring_pass(&merged_times, &raw_ys, params);
        let mut smooth_xs = reverse_spring_pass(&merged_times, &forward_xs, params);
        let mut smooth_ys = reverse_spring_pass(&merged_times, &forward_ys, params);

        for c in 0..click_anchors.len() {
            let anchor = click_anchors[c];
            let tc = anchor.time;
            let idx = anchor.grid_index;
            let residual_x = anchor.location.x - smooth_xs[idx];
            let residual_y = anchor.location.y - smooth_ys[idx];

            let left_bound = if c > 0 {
                (tc - CLICK_ANCHOR_HALF_WINDOW).max((click_anchors[c - 1].time + tc) * 0.5)
            } else {
                tc - CLICK_ANCHOR_HALF_WINDOW
            };
            let right_bound = if c + 1 < click_anchors.len() {
                (tc + CLICK_ANCHOR_HALF_WINDOW).min((tc + click_anchors[c + 1].time) * 0.5)
            } else {
                tc + CLICK_ANCHOR_HALF_WINDOW
            };

            let left_span = tc - left_bound;
            if left_span > 0.0 && idx > 0 {
                let mut j = idx;
                while j > 0 {
                    j -= 1;
                    if merged_times[j] <= left_bound {
                        break;
                    }
                    let weight = quintic_smoother_step((merged_times[j] - left_bound) / left_span);
                    smooth_xs[j] += residual_x * weight;
                    smooth_ys[j] += residual_y * weight;
                }
            }

            let right_span = right_bound - tc;
            if right_span > 0.0 {
                let mut j = idx + 1;
                while j < n && merged_times[j] < right_bound {
                    let weight =
                        quintic_smoother_step((right_bound - merged_times[j]) / right_span);
                    smooth_xs[j] += residual_x * weight;
                    smooth_ys[j] += residual_y * weight;
                    j += 1;
                }
            }

            smooth_xs[idx] = anchor.location.x;
            smooth_ys[idx] = anchor.location.y;
        }

        BakedPointerTrack {
            times: merged_times,
            xs: smooth_xs,
            ys: smooth_ys,
        }
    }

    fn sample_baked(baked: &BakedPointerTrack, time: f64) -> NormalizedPoint {
        let n = baked.times.len();
        if n == 0 {
            return NormalizedPoint { x: 0.5, y: 0.5 };
        }
        if time <= baked.times[0] {
            return NormalizedPoint {
                x: baked.xs[0],
                y: baked.ys[0],
            };
        }
        if time >= baked.times[n - 1] {
            return NormalizedPoint {
                x: baked.xs[n - 1],
                y: baked.ys[n - 1],
            };
        }

        let idx = find_last_time_index_at_or_before(&baked.times, time);
        if baked.times[idx] == time {
            return NormalizedPoint {
                x: baked.xs[idx],
                y: baked.ys[idx],
            };
        }
        if idx + 1 < n && baked.times[idx + 1] == time {
            return NormalizedPoint {
                x: baked.xs[idx + 1],
                y: baked.ys[idx + 1],
            };
        }
        let t0 = baked.times[idx];
        let t1 = baked.times[idx + 1];
        let alpha = (time - t0) / (t1 - t0);
        NormalizedPoint {
            x: baked.xs[idx] + (baked.xs[idx + 1] - baked.xs[idx]) * alpha,
            y: baked.ys[idx] + (baked.ys[idx + 1] - baked.ys[idx]) * alpha,
        }
    }

    fn resolve_cut_bridged_position(
        baked: &BakedPointerTrack,
        segments: &[TimelineSegment],
        seg_idx: usize,
        clamped_output: f64,
        base_position: NormalizedPoint,
    ) -> NormalizedPoint {
        let curr = &segments[seg_idx];
        let mut chosen: Option<(usize, usize, f64, f64, f64)> = None;

        if seg_idx > 0 {
            let prev = &segments[seg_idx - 1];
            if is_discontinuous_cut(prev, curr) {
                let cut_time = prev.output_end;
                let half_window = compute_cut_bridge_half_window(segments, seg_idx - 1, seg_idx);
                let distance = (clamped_output - cut_time).abs();
                if half_window > TIMESTAMP_EPSILON && distance <= half_window + TIMESTAMP_EPSILON {
                    chosen = Some((seg_idx - 1, seg_idx, cut_time, half_window, distance));
                }
            }
        }

        if seg_idx + 1 < segments.len() {
            let next = &segments[seg_idx + 1];
            if is_discontinuous_cut(curr, next) {
                let cut_time = curr.output_end;
                let half_window = compute_cut_bridge_half_window(segments, seg_idx, seg_idx + 1);
                let distance = (clamped_output - cut_time).abs();
                let prev_dist = chosen.map_or(f64::INFINITY, |c| c.4);
                if half_window > TIMESTAMP_EPSILON
                    && distance <= half_window + TIMESTAMP_EPSILON
                    && distance < prev_dist
                {
                    chosen = Some((seg_idx, seg_idx + 1, cut_time, half_window, distance));
                }
            }
        }

        let Some((left_idx, right_idx, cut_time, half_window, _)) = chosen else {
            return base_position;
        };

        let p_prev = Self::sample_baked(baked, segments[left_idx].source_end);
        let p_next = Self::sample_baked(baked, segments[right_idx].source_start);
        let u = (clamped_output - (cut_time - half_window)) / (half_window * 2.0);
        let weight = quintic_smoother_step(u);
        NormalizedPoint {
            x: p_prev.x + (p_next.x - p_prev.x) * weight,
            y: p_prev.y + (p_next.y - p_prev.y) * weight,
        }
    }

    fn evaluate_rotation_radians(
        baked: &BakedPointerTrack,
        time: f64,
        current_pos: NormalizedPoint,
    ) -> f64 {
        if baked.times.len() < 2 {
            return 0.0;
        }
        let start_time = baked.times[0];
        if time <= start_time + TIMESTAMP_EPSILON {
            return 0.0;
        }
        let t_short = start_time.max(time - TILT_SHORT_WINDOW_SEC);
        let t_long = start_time.max(time - TILT_LONG_WINDOW_SEC);
        let dt_short = time - t_short;
        let dt_long = t_short - t_long;
        if dt_short <= 1e-6 || dt_long <= 1e-6 {
            return 0.0;
        }
        let p_short = Self::sample_baked(baked, t_short);
        let p_long = Self::sample_baked(baked, t_long);
        let vx_short = (current_pos.x - p_short.x) / dt_short;
        let vy_short = (current_pos.y - p_short.y) / dt_short;
        let vx_long = (p_short.x - p_long.x) / dt_long;
        let vy_long = (p_short.y - p_long.y) / dt_long;
        let cross = vx_long * vy_short - vy_long * vx_short;
        (cross * TILT_CROSS_GAIN).tanh() * MAX_CURSOR_TILT_RADIANS
    }

    fn build_press_segments_in_range(
        &self,
        start_idx: usize,
        end_idx: usize,
    ) -> Vec<PressMotionSegment> {
        if start_idx > end_idx || end_idx >= self.button_events.len() {
            return Vec::new();
        }
        let mut segments = Vec::new();
        let mut left_down = false;
        let mut right_down = false;
        let mut any_down = false;
        let mut seg_start_time = self.button_events[start_idx].time;
        let mut seg_start_scale = 1.0;
        let mut seg_target_scale = 1.0;
        let mut seg_duration = 0.0;

        let sample_seg =
            |t: f64, st: f64, ss: f64, ts: f64, dur: f64| -> f64 {
                if dur <= 0.0 || t + TIMESTAMP_EPSILON >= st + dur {
                    return ts;
                }
                ss + (ts - ss) * ease_out_cubic((t - st) / dur)
            };

        for ev in &self.button_events[start_idx..=end_idx] {
            match ev.kind {
                PointerEventKind::LeftClick => left_down = true,
                PointerEventKind::RightClick => right_down = true,
                PointerEventKind::LeftUp => left_down = false,
                PointerEventKind::RightUp => right_down = false,
                PointerEventKind::Move => {}
            }
            let next_down = left_down || right_down;
            if next_down != any_down {
                let current_scale = sample_seg(
                    ev.time,
                    seg_start_time,
                    seg_start_scale,
                    seg_target_scale,
                    seg_duration,
                );
                any_down = next_down;
                seg_start_time = ev.time;
                seg_start_scale = current_scale;
                seg_target_scale = if next_down { PRESSED_SCALE } else { 1.0 };
                seg_duration = if next_down {
                    PRESS_DOWN_DURATION_SEC
                } else {
                    PRESS_UP_DURATION_SEC
                };
                segments.push(PressMotionSegment {
                    start_time: seg_start_time,
                    start_scale: seg_start_scale,
                    target_scale: seg_target_scale,
                    duration: seg_duration,
                });
            }
        }
        segments
    }

    fn evaluate_press_scale(&mut self, time: f64, min_source: f64, max_source: f64) -> f64 {
        if self.button_events.is_empty() {
            return 1.0;
        }
        let key = (min_source.to_bits(), max_source.to_bits());
        if !self.segment_press_cache.contains_key(&key) {
            let start_idx =
                find_first_event_index_at_or_after(&self.button_events, min_source - TIMESTAMP_EPSILON);
            let end_idx =
                find_last_event_index_at_or_before(&self.button_events, max_source + TIMESTAMP_EPSILON);
            let segs = match end_idx {
                Some(ei) if start_idx <= ei => self.build_press_segments_in_range(start_idx, ei),
                _ => Vec::new(),
            };
            self.segment_press_cache.insert(key, segs);
        }
        let segments = &self.segment_press_cache[&key];
        if segments.is_empty() || time < segments[0].start_time {
            return 1.0;
        }
        let mut low = 0usize;
        let mut high = segments.len() - 1;
        let mut answer = 0usize;
        while low <= high {
            let mid = (low + high) / 2;
            if segments[mid].start_time <= time {
                answer = mid;
                low = mid + 1;
            } else {
                if mid == 0 {
                    break;
                }
                high = mid - 1;
            }
        }
        let seg = segments[answer];
        if seg.duration <= 0.0 || time + TIMESTAMP_EPSILON >= seg.start_time + seg.duration {
            return seg.target_scale;
        }
        let progress = (time - seg.start_time) / seg.duration;
        seg.start_scale + (seg.target_scale - seg.start_scale) * ease_out_cubic(progress)
    }

    fn build_idle_segments(&self) -> Vec<IdleFadeSegment> {
        let n = self.events.len();
        if n == 0 {
            return Vec::new();
        }
        let first_time = self.events[0].time;
        let min_idle_time = first_time + IDLE_HIDE_DELAY_SEC;

        let mut prefix_dist = vec![0.0; n + 1];
        let mut is_btn = vec![0i32; n];
        is_btn[0] = i32::from(is_button_event(self.events[0].kind));
        for i in 1..n {
            let prev = self.events[i - 1].location;
            let curr = self.events[i].location;
            prefix_dist[i + 1] = prefix_dist[i] + (curr.x - prev.x).hypot(curr.y - prev.y);
            is_btn[i] = i32::from(is_button_event(self.events[i].kind));
        }

        let mut candidates = Vec::with_capacity(n * 2);
        for ev in &self.events {
            candidates.push(ev.time);
            candidates.push(ev.time + IDLE_HIDE_DELAY_SEC);
        }
        candidates.sort_by(|a, b| a.total_cmp(b));

        let mut segments = Vec::new();
        let mut is_idle = false;
        let mut seg_start_time = first_time;
        let mut seg_start_opacity = 1.0;
        let mut seg_target_opacity = 1.0;
        let mut seg_duration = 0.0;

        let sample_seg = |t: f64, st: f64, so: f64, to: f64, dur: f64| -> f64 {
            if dur <= 0.0 || t + TIMESTAMP_EPSILON >= st + dur {
                return to;
            }
            let progress = clamp((t - st) / dur, 0.0, 1.0);
            so + (to - so) * progress
        };

        let mut left = 0usize;
        let mut right = 0usize;
        let mut window_btn_count = 0i32;
        let mut prev_candidate = f64::NEG_INFINITY;

        for t in candidates {
            if t - prev_candidate <= TIMESTAMP_EPSILON {
                continue;
            }
            prev_candidate = t;

            while right < n && self.events[right].time <= t + TIMESTAMP_EPSILON {
                window_btn_count += is_btn[right];
                right += 1;
            }
            let window_start = t - IDLE_HIDE_DELAY_SEC;
            while left < right && self.events[left].time <= window_start + TIMESTAMP_EPSILON {
                window_btn_count -= is_btn[left];
                left += 1;
            }
            let window_dist = prefix_dist[right] - prefix_dist[left];
            let next_idle = t >= min_idle_time - TIMESTAMP_EPSILON
                && window_btn_count == 0
                && window_dist < IDLE_MOVE_DEADZONE - TIMESTAMP_EPSILON;

            if next_idle != is_idle {
                let current_opacity = sample_seg(
                    t,
                    seg_start_time,
                    seg_start_opacity,
                    seg_target_opacity,
                    seg_duration,
                );
                is_idle = next_idle;
                seg_start_time = t;
                seg_start_opacity = current_opacity;
                seg_target_opacity = if next_idle { 0.0 } else { 1.0 };
                seg_duration = if next_idle {
                    IDLE_FADE_OUT_SEC
                } else {
                    IDLE_FADE_IN_SEC
                };
                segments.push(IdleFadeSegment {
                    start_time: seg_start_time,
                    start_opacity: seg_start_opacity,
                    target_opacity: seg_target_opacity,
                    duration: seg_duration,
                });
            }
        }
        segments
    }

    fn evaluate_idle_opacity(&self, time: f64) -> f64 {
        if self.idle_segments.is_empty() || time < self.idle_segments[0].start_time {
            return 1.0;
        }
        let mut low = 0usize;
        let mut high = self.idle_segments.len() - 1;
        let mut answer = 0usize;
        while low <= high {
            let mid = (low + high) / 2;
            if self.idle_segments[mid].start_time <= time {
                answer = mid;
                low = mid + 1;
            } else {
                if mid == 0 {
                    break;
                }
                high = mid - 1;
            }
        }
        let seg = self.idle_segments[answer];
        if seg.duration <= 0.0 || time + TIMESTAMP_EPSILON >= seg.start_time + seg.duration {
            return seg.target_opacity;
        }
        let progress = clamp((time - seg.start_time) / seg.duration, 0.0, 1.0);
        seg.start_opacity + (seg.target_opacity - seg.start_opacity) * progress
    }

    fn evaluate_click_phase(&self, time: f64, min_source: f64, max_source: f64) -> Option<f64> {
        if self.clicks.is_empty() {
            return None;
        }
        let query_time = time.min(max_source);
        let idx = find_last_event_index_at_or_before(&self.clicks, query_time)?;
        let click = &self.clicks[idx];
        if click.time < min_source - TIMESTAMP_EPSILON {
            return None;
        }
        let elapsed = time - click.time;
        if elapsed < 0.0 || elapsed > CLICK_RIPPLE_DURATION {
            return None;
        }
        Some(elapsed / CLICK_RIPPLE_DURATION)
    }

    pub fn evaluate_at_output(
        &mut self,
        output_time: f64,
        timeline_map: &TimelineMap,
        config: &CursorConfig,
    ) -> PointerEvaluation {
        let Some(seg_idx) = timeline_map.find_segment_index_at_output(output_time) else {
            return PointerEvaluation {
                position: NormalizedPoint { x: 0.5, y: 0.5 },
                in_bounds: false,
                cursor_kind: CursorKind::Arrow,
                opacity: if config.style == CursorRenderStyle::Hidden {
                    0.0
                } else {
                    1.0
                },
                rotation_radians: 0.0,
                press_scale: 1.0,
                click_phase: None,
            };
        };

        let seg = &timeline_map.segments[seg_idx];
        let clamped_output = clamp(output_time, seg.output_start, seg.output_end);
        let source_time = clamp(
            seg.source_start + (clamped_output - seg.output_start),
            seg.source_start,
            seg.source_end,
        );

        let raw = self.sample_raw(source_time);
        let Some(baked) = self.baked.as_ref() else {
            return PointerEvaluation {
                position: NormalizedPoint { x: 0.5, y: 0.5 },
                in_bounds: false,
                cursor_kind: CursorKind::Arrow,
                opacity: if config.style == CursorRenderStyle::Hidden {
                    0.0
                } else {
                    1.0
                },
                rotation_radians: 0.0,
                press_scale: 1.0,
                click_phase: None,
            };
        };

        let base_position = Self::sample_baked(baked, source_time);
        let position = Self::resolve_cut_bridged_position(
            baked,
            &timeline_map.segments,
            seg_idx,
            clamped_output,
            base_position,
        );
        let rotation_radians = Self::evaluate_rotation_radians(baked, source_time, position);
        let opacity = if config.style == CursorRenderStyle::Hidden {
            0.0
        } else if config.auto_hide_idle {
            self.evaluate_idle_opacity(source_time)
        } else {
            1.0
        };
        let click_phase = if config.click_ripple {
            self.evaluate_click_phase(source_time, seg.source_start, seg.source_end)
        } else {
            None
        };
        let press_scale = self.evaluate_press_scale(source_time, seg.source_start, seg.source_end);

        PointerEvaluation {
            position,
            in_bounds: raw.in_bounds,
            cursor_kind: raw.cursor_kind,
            opacity,
            rotation_radians,
            press_scale,
            click_phase,
        }
    }
}

fn raw_spring_response(t: f64) -> f64 {
    let omega_d = SPRING_OMEGA * (1.0 - SPRING_DAMPING_RATIO * SPRING_DAMPING_RATIO).sqrt();
    let decay = (-SPRING_DAMPING_RATIO * SPRING_OMEGA * t).exp();
    let cos_term = (omega_d * t).cos();
    let sin_term = ((SPRING_DAMPING_RATIO * SPRING_OMEGA) / omega_d) * (omega_d * t).sin();
    1.0 - decay * (cos_term + sin_term)
}

pub fn evaluate_zoom_easing(t: f64, easing: ZoomEasing) -> f64 {
    let u = clamp(t, 0.0, 1.0);
    if u <= 0.0 {
        return 0.0;
    }
    if u >= 1.0 {
        return 1.0;
    }
    match easing {
        ZoomEasing::Linear => u,
        ZoomEasing::Cubic => {
            if u < 0.5 {
                4.0 * u * u * u
            } else {
                1.0 - (-2.0 * u + 2.0).powi(3) / 2.0
            }
        }
        ZoomEasing::Spring => raw_spring_response(u) / raw_spring_response(1.0),
    }
}

pub fn evaluate_zoom_clip_progress(clip: &ZoomClip, time: f64) -> f64 {
    if clip.end_time <= clip.start_time || time <= clip.start_time || time >= clip.end_time {
        return 0.0;
    }
    let duration = (clip.end_time - clip.start_time).max(0.0);
    let max_phase = duration * MAX_ZOOM_TRANSITION_RATIO;
    let enter_duration = clip.enter_duration.max(0.0).min(max_phase);
    let exit_duration = clip.exit_duration.max(0.0).min(max_phase);

    if enter_duration > 0.0 && time < clip.start_time + enter_duration {
        return evaluate_zoom_easing((time - clip.start_time) / enter_duration, clip.easing);
    }
    let exit_start = clip.end_time - exit_duration;
    if exit_duration > 0.0 && time > exit_start {
        return 1.0 - evaluate_zoom_easing((time - exit_start) / exit_duration, clip.easing);
    }
    1.0
}

#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub struct EvaluatedZoomState {
    pub scale: f64,
    pub focus: NormalizedPoint,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EulerAngles3D {
    pub rotate_x: f64,
    pub rotate_y: f64,
    pub rotate_z: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvaluatedZoomMotionState {
    pub scale: f64,
    pub focus: NormalizedPoint,
    pub progress: f64,
    pub motion_type: ZoomMotionType,
    pub rotate_x: f64,
    pub rotate_y: f64,
    pub rotate_z: f64,
    pub offset_x: f64,
    pub offset_y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardHomographyParams {
    pub width: f64,
    pub height: f64,
    pub scale: f64,
    pub anchor_x: f64,
    pub anchor_y: f64,
    pub rotate_x: f64,
    pub rotate_y: f64,
    pub rotate_z: f64,
    pub offset_x: f64,
    pub offset_y: f64,
}

pub fn get_motion_3d_max_angle(intensity: Option<Motion3DIntensity>) -> f64 {
    match intensity.unwrap_or(Motion3DIntensity::Default) {
        Motion3DIntensity::Subtle => 7.0,
        Motion3DIntensity::Default => 13.0,
        Motion3DIntensity::Strong => 20.0,
    }
}

pub fn compute_motion_3d_target_angles(clip: &ZoomClip, focus: NormalizedPoint) -> EulerAngles3D {
    if clip.motion_type.unwrap_or(ZoomMotionType::TwoD) != ZoomMotionType::ThreeD {
        return EulerAngles3D {
            rotate_x: 0.0,
            rotate_y: 0.0,
            rotate_z: 0.0,
        };
    }

    let max_deg = get_motion_3d_max_angle(clip.intensity);
    match clip.tilt_preset.unwrap_or(Motion3DTiltPreset::Auto) {
        Motion3DTiltPreset::Auto => {
            let dx = clamp(focus.x - 0.5, -0.5, 0.5) * 2.0;
            let dy = clamp(focus.y - 0.5, -0.5, 0.5) * 2.0;
            EulerAngles3D {
                rotate_x: dy * max_deg * TILT_AUTO_RX_SLOPE
                    + max_deg * TILT_AUTO_RX_BIAS * (1.0 - dy.abs()),
                rotate_y: -dx * max_deg * TILT_AUTO_RY_SLOPE
                    + max_deg * TILT_AUTO_RY_BIAS * (1.0 - dx.abs()),
                rotate_z: -dx * dy * max_deg * TILT_AUTO_RZ_SLOPE,
            }
        }
        Motion3DTiltPreset::Left => EulerAngles3D {
            rotate_x: max_deg * TILT_AUTO_RX_BIAS,
            rotate_y: max_deg * TILT_AUTO_RY_SLOPE,
            rotate_z: 0.0,
        },
        Motion3DTiltPreset::Right => EulerAngles3D {
            rotate_x: max_deg * TILT_AUTO_RX_BIAS,
            rotate_y: -max_deg * TILT_AUTO_RY_SLOPE,
            rotate_z: 0.0,
        },
        Motion3DTiltPreset::Top => EulerAngles3D {
            rotate_x: -max_deg * TILT_AUTO_RX_SLOPE,
            rotate_y: 0.0,
            rotate_z: 0.0,
        },
        Motion3DTiltPreset::Bottom => EulerAngles3D {
            rotate_x: max_deg * TILT_AUTO_RX_SLOPE,
            rotate_y: 0.0,
            rotate_z: 0.0,
        },
        Motion3DTiltPreset::Custom => EulerAngles3D {
            rotate_x: clamp(
                clip.rotate_x.unwrap_or(0.0),
                -MAX_CUSTOM_ROTATE_X_DEG,
                MAX_CUSTOM_ROTATE_X_DEG,
            ),
            rotate_y: clamp(
                clip.rotate_y.unwrap_or(0.0),
                -MAX_CUSTOM_ROTATE_Y_DEG,
                MAX_CUSTOM_ROTATE_Y_DEG,
            ),
            rotate_z: clamp(
                clip.rotate_z.unwrap_or(0.0),
                -MAX_CUSTOM_ROTATE_Z_DEG,
                MAX_CUSTOM_ROTATE_Z_DEG,
            ),
        },
    }
}

pub fn evaluate_zoom_motion_state(
    zooms: &[ZoomClip],
    time: f64,
    pointer_focus: Option<NormalizedPoint>,
) -> EvaluatedZoomMotionState {
    let mut active_clip: Option<&ZoomClip> = None;
    let mut best_progress = 0.0;

    for clip in zooms {
        if time <= clip.start_time || time >= clip.end_time {
            continue;
        }
        let progress = evaluate_zoom_clip_progress(clip, time);
        if progress > best_progress {
            best_progress = progress;
            active_clip = Some(clip);
        }
    }

    let Some(clip) = active_clip else {
        return EvaluatedZoomMotionState {
            scale: 1.0,
            focus: NormalizedPoint { x: 0.5, y: 0.5 },
            progress: 0.0,
            motion_type: ZoomMotionType::TwoD,
            rotate_x: 0.0,
            rotate_y: 0.0,
            rotate_z: 0.0,
            offset_x: 0.0,
            offset_y: 0.0,
        };
    };
    if best_progress <= 0.0 {
        return EvaluatedZoomMotionState {
            scale: 1.0,
            focus: NormalizedPoint { x: 0.5, y: 0.5 },
            progress: 0.0,
            motion_type: ZoomMotionType::TwoD,
            rotate_x: 0.0,
            rotate_y: 0.0,
            rotate_z: 0.0,
            offset_x: 0.0,
            offset_y: 0.0,
        };
    }

    let focus = if clip.mode == ZoomFocusMode::Auto {
        if let Some(pf) = pointer_focus {
            NormalizedPoint {
                x: clamp(pf.x, 0.0, 1.0),
                y: clamp(pf.y, 0.0, 1.0),
            }
        } else {
            clip.focus
        }
    } else {
        clip.focus
    };

    let clamped_target_scale = clamp(clip.scale, MIN_ZOOM_SCALE, MAX_ZOOM_SCALE);
    let motion_type = clip.motion_type.unwrap_or(ZoomMotionType::TwoD);
    let target_angles = compute_motion_3d_target_angles(clip, focus);
    let target_offset_x = if motion_type == ZoomMotionType::ThreeD && clip.mode == ZoomFocusMode::Fixed {
        clamp(clip.offset_x.unwrap_or(0.0), -MAX_MANUAL_OFFSET, MAX_MANUAL_OFFSET)
    } else {
        0.0
    };
    let target_offset_y = if motion_type == ZoomMotionType::ThreeD && clip.mode == ZoomFocusMode::Fixed {
        clamp(clip.offset_y.unwrap_or(0.0), -MAX_MANUAL_OFFSET, MAX_MANUAL_OFFSET)
    } else {
        0.0
    };

    EvaluatedZoomMotionState {
        scale: 1.0 + (clamped_target_scale - 1.0) * best_progress,
        focus,
        progress: best_progress,
        motion_type,
        rotate_x: target_angles.rotate_x * best_progress,
        rotate_y: target_angles.rotate_y * best_progress,
        rotate_z: target_angles.rotate_z * best_progress,
        offset_x: target_offset_x * best_progress,
        offset_y: target_offset_y * best_progress,
    }
}

/// Computes the forward 3x3 perspective homography `H` (row-major) mapping card-local pixels
/// `(px, py, 1)` to output canvas homogeneous coordinates `(ox * w, oy * w, w)`.
/// Rotation order: `R = Rz(rotate_z) * Ry(rotate_y) * Rx(rotate_x)`.
/// Focal length: `f = 1.65 * max(width, height)`.
pub fn compute_card_homography(params: &CardHomographyParams) -> [f64; 9] {
    let rx = params.rotate_x * DEG_TO_RAD;
    let ry = params.rotate_y * DEG_TO_RAD;
    let rz = params.rotate_z * DEG_TO_RAD;

    let (sx_rot, cx_rot) = rx.sin_cos();
    let (sy_rot, cy_rot) = ry.sin_cos();
    let (sz_rot, cz_rot) = rz.sin_cos();

    // First two columns of R = Rz(rz) * Ry(ry) * Rx(rx) acting on the z = 0 card plane.
    let r00 = cz_rot * cy_rot;
    let r10 = sz_rot * cy_rot;
    let r20 = -sy_rot;

    let r01 = cz_rot * sy_rot * sx_rot - sz_rot * cx_rot;
    let r11 = sz_rot * sy_rot * sx_rot + cz_rot * cx_rot;
    let r21 = cy_rot * sx_rot;

    let f = PERSPECTIVE_FOCAL_FACTOR * params.width.max(params.height).max(1.0);
    let c0 = -params.anchor_x * params.scale + params.offset_x * params.width;
    let c1 = -params.anchor_y * params.scale + params.offset_y * params.height;
    let cx = params.width * 0.5;
    let cy = params.height * 0.5;

    let h20 = -(r20 * params.scale) / f;
    let h21 = -(r21 * params.scale) / f;
    let h22 = 1.0 - (r20 * c0 + r21 * c1) / f;

    let h00 = r00 * params.scale + cx * h20;
    let h01 = r01 * params.scale + cx * h21;
    let h02 = r00 * c0 + r01 * c1 + cx * h22;

    let h10 = r10 * params.scale + cy * h20;
    let h11 = r11 * params.scale + cy * h21;
    let h12 = r10 * c0 + r11 * c1 + cy * h22;

    [h00, h01, h02, h10, h11, h12, h20, h21, h22]
}

pub fn invert_mat3(m: &[f64; 9]) -> Option<[f64; 9]> {
    let [m00, m01, m02, m10, m11, m12, m20, m21, m22] = *m;

    let a00 = m11 * m22 - m12 * m21;
    let a01 = -(m01 * m22 - m02 * m21);
    let a02 = m01 * m12 - m02 * m11;

    let a10 = -(m10 * m22 - m12 * m20);
    let a11 = m00 * m22 - m02 * m20;
    let a12 = -(m00 * m12 - m02 * m10);

    let a20 = m10 * m21 - m11 * m20;
    let a21 = -(m00 * m21 - m01 * m20);
    let a22 = m00 * m11 - m01 * m10;

    let det = m00 * a00 + m01 * a10 + m02 * a20;
    if !det.is_finite() || det.abs() <= DETERMINANT_EPSILON {
        return None;
    }

    let inv_det = 1.0 / det;
    Some([
        a00 * inv_det,
        a01 * inv_det,
        a02 * inv_det,
        a10 * inv_det,
        a11 * inv_det,
        a12 * inv_det,
        a20 * inv_det,
        a21 * inv_det,
        a22 * inv_det,
    ])
}

/// Computes the analytic 3x3 inverse homography `H^-1` mapping output canvas pixels `(ox, oy, 1)`
/// back to card-local homogeneous coordinates `(px * w, py * w, w)`.
/// Falls back safely to a 2D affine inverse (or identity) if the determinant is near zero.
pub fn compute_card_homography_inverse(params: &CardHomographyParams) -> [f64; 9] {
    let forward = compute_card_homography(params);
    if let Some(inverse) = invert_mat3(&forward) {
        return inverse;
    }

    let safe_scale = if params.scale.is_finite() && params.scale.abs() > 1e-6 {
        params.scale
    } else {
        1.0
    };
    let fallback = compute_card_homography(&CardHomographyParams {
        width: if params.width.is_finite() && params.width > 0.0 {
            params.width
        } else {
            1.0
        },
        height: if params.height.is_finite() && params.height > 0.0 {
            params.height
        } else {
            1.0
        },
        scale: safe_scale,
        anchor_x: if params.anchor_x.is_finite() {
            params.anchor_x
        } else {
            0.0
        },
        anchor_y: if params.anchor_y.is_finite() {
            params.anchor_y
        } else {
            0.0
        },
        rotate_x: 0.0,
        rotate_y: 0.0,
        rotate_z: 0.0,
        offset_x: if params.offset_x.is_finite() {
            params.offset_x
        } else {
            0.0
        },
        offset_y: if params.offset_y.is_finite() {
            params.offset_y
        } else {
            0.0
        },
    });
    invert_mat3(&fallback).unwrap_or([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0])
}

#[cfg(test)]
pub fn project_point_by_homography(h: &[f64; 9], x: f64, y: f64) -> (f64, f64, f64) {
    let w = h[6] * x + h[7] * y + h[8];
    let safe_w = if w.abs() > DETERMINANT_EPSILON { w } else { 1.0 };
    (
        (h[0] * x + h[1] * y + h[2]) / safe_w,
        (h[3] * x + h[4] * y + h[5]) / safe_w,
        w,
    )
}

#[cfg(test)]
pub fn evaluate_zoom_state(
    zooms: &[ZoomClip],
    time: f64,
    pointer_focus: Option<NormalizedPoint>,
) -> EvaluatedZoomState {
    let state = evaluate_zoom_motion_state(zooms, time, pointer_focus);
    EvaluatedZoomState {
        scale: state.scale,
        focus: state.focus,
    }
}

pub fn get_raw_header_height(frame_style: FrameStyle, scale_factor: f64) -> f64 {
    match frame_style {
        FrameStyle::None => 0.0,
        FrameStyle::Browser => 34.0 * scale_factor,
        FrameStyle::Win11 => 30.0 * scale_factor,
    }
}

pub fn compute_contained_rect(
    container_x: f64,
    container_y: f64,
    container_width: f64,
    container_height: f64,
    source_width: f64,
    source_height: f64,
) -> Rect {
    if container_width <= 0.0 || container_height <= 0.0 {
        return Rect {
            x: container_x,
            y: container_y,
            width: 0.0,
            height: 0.0,
        };
    }
    let aspect = if source_width > 0.0 && source_height > 0.0 {
        source_width / source_height
    } else {
        container_width / container_height
    };
    let (width, height) = if container_width / container_height >= aspect {
        (container_height * aspect, container_height)
    } else {
        (container_width, container_width / aspect)
    };
    Rect {
        x: container_x + (container_width - width) * 0.5,
        y: container_y + (container_height - height) * 0.5,
        width,
        height,
    }
}

pub fn fit_card_rect(
    canvas_width: f64,
    canvas_height: f64,
    source_width: f64,
    source_height: f64,
    requested_padding: f64,
    reserved_header_height: f64,
) -> Rect {
    let short_edge = canvas_width.min(canvas_height);
    let min_edge = MIN_VISIBLE_CARD_EDGE_RATIO * short_edge;
    let aspect = if source_width > 0.0 && source_height > 0.0 {
        source_width / source_height
    } else {
        canvas_width / canvas_height
    };
    let header_reserve = reserved_header_height.max(0.0);

    let compute_size = |pad: f64| -> (f64, f64) {
        let avail_w = (canvas_width - pad * 2.0).max(0.0);
        let avail_h = (canvas_height - pad * 2.0).max(0.0);
        if avail_w <= 0.0 || avail_h <= 0.0 {
            return (0.0, 0.0);
        }
        let effective_header = header_reserve.min(avail_h * 0.3);
        let content_avail_h = (avail_h - effective_header).max(0.0);
        if content_avail_h <= 0.0 {
            return (avail_w, avail_h);
        }
        if avail_w / content_avail_h >= aspect {
            (content_avail_h * aspect, content_avail_h + effective_header)
        } else {
            (avail_w, avail_w / aspect + effective_header)
        }
    };

    let max_pad = (short_edge * 0.5 - 1.0).max(0.0);
    let mut pad = clamp(requested_padding, 0.0, max_pad);
    let mut size = compute_size(pad);

    if size.0.min(size.1) < min_edge {
        let full_size = compute_size(0.0);
        if full_size.0.min(full_size.1) <= min_edge {
            size = full_size;
        } else {
            let mut low = 0.0;
            let mut high = pad;
            for _ in 0..24 {
                let mid = (low + high) * 0.5;
                let candidate = compute_size(mid);
                if candidate.0.min(candidate.1) >= min_edge {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            pad = low;
            size = compute_size(pad);
        }
    }

    Rect {
        x: (canvas_width - size.0) * 0.5,
        y: (canvas_height - size.1) * 0.5,
        width: size.0,
        height: size.1,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FrameCursorRenderParams {
    pub position: NormalizedPoint,
    pub opacity: f64,
    pub rotation_radians: f64,
    pub press_scale: f64,
    pub click_phase: Option<f64>,
    pub style: CursorRenderStyle,
    pub click_effect: CursorClickEffect,
    pub scale: f64,
    pub cursor_kind: CursorKind,
}

#[derive(Debug, Clone)]
pub struct FrameSceneParams {
    pub source_width: u32,
    pub source_height: u32,
    pub output_time_sec: f64,
    pub zoom: EvaluatedZoomMotionState,
    pub cursor: Option<FrameCursorRenderParams>,
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_frame_scene(
    frame_idx: u64,
    fps: u32,
    width: u32,
    height: u32,
    source_width: u32,
    source_height: u32,
    timeline_map: &TimelineMap,
    zooms: &[ZoomClip],
    cursor_cfg: &CursorConfig,
    pointer_engine: Option<&mut PointerTrackEngine>,
) -> FrameSceneParams {
    let output_time = (frame_idx as f64 / fps.max(1) as f64).min(timeline_map.total_duration);
    let pointer_eval = pointer_engine
        .map(|eng| eng.evaluate_at_output(output_time, timeline_map, cursor_cfg));
    let zoom = evaluate_zoom_motion_state(
        zooms,
        output_time,
        pointer_eval.map(|p| p.position),
    );
    let cursor = pointer_eval.and_then(|pe| {
        if pe.in_bounds && pe.opacity > CURSOR_VISIBILITY_EPSILON {
            Some(FrameCursorRenderParams {
                position: pe.position,
                opacity: pe.opacity,
                rotation_radians: pe.rotation_radians,
                press_scale: pe.press_scale,
                click_phase: pe.click_phase,
                style: cursor_cfg.style,
                click_effect: cursor_cfg.click_effect,
                scale: cursor_cfg.scale,
                cursor_kind: pe.cursor_kind,
            })
        } else {
            None
        }
    });

    FrameSceneParams {
        source_width: if source_width > 0 { source_width } else { width },
        source_height: if source_height > 0 {
            source_height
        } else {
            height
        },
        output_time_sec: output_time,
        zoom,
        cursor,
    }
}

pub fn parse_hex_color(hex: &str) -> [f32; 3] {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        ) {
            return [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0];
        }
    } else if s.len() == 3 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..1], 16),
            u8::from_str_radix(&s[1..2], 16),
            u8::from_str_radix(&s[2..3], 16),
        ) {
            return [
                (r * 17) as f32 / 255.0,
                (g * 17) as f32 / 255.0,
                (b * 17) as f32 / 255.0,
            ];
        }
    }
    [1.0, 1.0, 1.0]
}

/// Computes the 2x3 inverse affine transform mapping output canvas pixel `(ox, oy)` back
/// to card-space coordinates `(px, py)` matching Canvas2D's transform order:
/// `translate(w/2, h/2) * [tilt3D] * scale(zoom, zoom) * translate(-anchorX, -anchorY)`.
#[cfg(test)]
pub fn compute_inverse_camera_transform(
    width: f64,
    height: f64,
    appearance: &AppearanceConfig,
    zoom: EvaluatedZoomState,
    card: Rect,
    output_time_sec: f64,
) -> ([f32; 4], [f32; 2]) {
    let zoom_scale = zoom.scale.max(1.0);
    let focus_x = card.x + clamp(zoom.focus.x, 0.0, 1.0) * card.width;
    let focus_y = card.y + clamp(zoom.focus.y, 0.0, 1.0) * card.height;
    let half_w = width / (2.0 * zoom_scale);
    let half_h = height / (2.0 * zoom_scale);
    let anchor_x = clamp(focus_x, half_w, width - half_w);
    let anchor_y = clamp(focus_y, half_h, height - half_h);

    // Forward linear matrix M = T_tilt * S(zoom_scale)
    // Canvas2D ctx.transform(a, b, c, d, e, f):
    //   x' = a*x + c*y + e
    //   y' = b*x + d*y + f
    let (a0, b0, c0, d0) = if appearance.tilt_3d {
        let t = if output_time_sec.is_finite() {
            output_time_sec
        } else {
            0.0
        };
        let skew = (t * 0.6).sin() * 0.018;
        (0.97, skew, -0.025, 0.96)
    } else {
        (1.0, 0.0, 0.0, 1.0)
    };

    let m00 = a0 * zoom_scale;
    let m10 = b0 * zoom_scale;
    let m01 = c0 * zoom_scale;
    let m11 = d0 * zoom_scale;

    let tx = width * 0.5 - (m00 * anchor_x + m01 * anchor_y);
    let ty = height * 0.5 - (m10 * anchor_x + m11 * anchor_y);

    let det = m00 * m11 - m01 * m10;
    let inv_det = if det.abs() > 1e-12 { 1.0 / det } else { 1.0 };

    let im00 = m11 * inv_det;
    let im01 = -m01 * inv_det;
    let im10 = -m10 * inv_det;
    let im11 = m00 * inv_det;

    let itx = -(im00 * tx + im01 * ty);
    let ity = -(im10 * tx + im11 * ty);

    (
        [im00 as f32, im01 as f32, im10 as f32, im11 as f32],
        [itx as f32, ity as f32],
    )
}

/// Computes the unified 3x3 inverse camera homography `H^-1` (row-major) mapping output canvas
/// pixel `(ox, oy, 1)` back to card-local homogeneous coordinates `(px * w, py * w, w)`.
/// - `ZoomMotionType::ThreeD` clips use true 3D perspective via `compute_card_homography_inverse`.
/// - `ZoomMotionType::TwoD` clips with legacy `appearance.tilt_3d` enabled keep the affine skew
///   compatibility path embedded in a 3x3 matrix whose bottom row is `[0.0, 0.0, 1.0]`.
/// - Standard `ZoomMotionType::TwoD` clips produce an exact 2D affine inverse with bottom row
///   `[0.0, 0.0, 1.0]`.
pub fn compute_inverse_camera_homography(
    width: f64,
    height: f64,
    appearance: &AppearanceConfig,
    zoom: EvaluatedZoomMotionState,
    card: Rect,
    output_time_sec: f64,
) -> [f64; 9] {
    let zoom_scale = zoom.scale.max(1.0);
    let focus_x = card.x + clamp(zoom.focus.x, 0.0, 1.0) * card.width;
    let focus_y = card.y + clamp(zoom.focus.y, 0.0, 1.0) * card.height;
    let half_w = width / (2.0 * zoom_scale);
    let half_h = height / (2.0 * zoom_scale);
    let anchor_x = clamp(focus_x, half_w, width - half_w);
    let anchor_y = clamp(focus_y, half_h, height - half_h);

    let has_3d_angles = zoom.rotate_x.abs() > 1e-6
        || zoom.rotate_y.abs() > 1e-6
        || zoom.rotate_z.abs() > 1e-6;
    if zoom.motion_type == ZoomMotionType::ThreeD || has_3d_angles {
        return compute_card_homography_inverse(&CardHomographyParams {
            width,
            height,
            scale: zoom_scale,
            anchor_x,
            anchor_y,
            rotate_x: zoom.rotate_x,
            rotate_y: zoom.rotate_y,
            rotate_z: zoom.rotate_z,
            offset_x: zoom.offset_x,
            offset_y: zoom.offset_y,
        });
    }

    if appearance.tilt_3d {
        let t = if output_time_sec.is_finite() {
            output_time_sec
        } else {
            0.0
        };
        let skew = (t * 0.6).sin() * 0.018;
        let m00 = 0.97 * zoom_scale;
        let m10 = skew * zoom_scale;
        let m01 = -0.025 * zoom_scale;
        let m11 = 0.96 * zoom_scale;

        let tx = width * 0.5 - (m00 * anchor_x + m01 * anchor_y) + zoom.offset_x * width;
        let ty = height * 0.5 - (m10 * anchor_x + m11 * anchor_y) + zoom.offset_y * height;

        let det = m00 * m11 - m01 * m10;
        let inv_det = if det.abs() > 1e-12 { 1.0 / det } else { 1.0 };

        let im00 = m11 * inv_det;
        let im01 = -m01 * inv_det;
        let im10 = -m10 * inv_det;
        let im11 = m00 * inv_det;
        let itx = -(im00 * tx + im01 * ty);
        let ity = -(im10 * tx + im11 * ty);

        return [im00, im01, itx, im10, im11, ity, 0.0, 0.0, 1.0];
    }

    compute_card_homography_inverse(&CardHomographyParams {
        width,
        height,
        scale: zoom_scale,
        anchor_x,
        anchor_y,
        rotate_x: 0.0,
        rotate_y: 0.0,
        rotate_z: 0.0,
        offset_x: zoom.offset_x,
        offset_y: zoom.offset_y,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::schema::{
        AspectRatioPreset, BackgroundPresetId, StopTrigger, ZoomOrigin,
    };

    #[test]
    fn zoom_easing_and_state_match_ts_spec() {
        assert!((evaluate_zoom_easing(0.0, ZoomEasing::Spring) - 0.0).abs() < 1e-9);
        assert!((evaluate_zoom_easing(1.0, ZoomEasing::Spring) - 1.0).abs() < 1e-9);
        assert!((evaluate_zoom_easing(0.5, ZoomEasing::Cubic) - 0.5).abs() < 1e-9);
        assert!((evaluate_zoom_easing(0.25, ZoomEasing::Linear) - 0.25).abs() < 1e-9);

        let clip = ZoomClip {
            id: "z1".into(),
            start_time: 1.0,
            end_time: 4.0,
            enter_duration: 0.7,
            exit_duration: 0.7,
            scale: 1.6,
            mode: ZoomFocusMode::Auto,
            focus: NormalizedPoint { x: 0.2, y: 0.3 },
            origin: ZoomOrigin::Automatic,
            easing: ZoomEasing::Spring,
            motion_type: None,
            intensity: None,
            tilt_preset: None,
            rotate_x: None,
            rotate_y: None,
            rotate_z: None,
            offset_x: None,
            offset_y: None,
        };
        let mid = evaluate_zoom_state(&[clip], 2.5, Some(NormalizedPoint { x: 0.8, y: 0.4 }));
        assert!((mid.scale - 1.6).abs() < 1e-9);
        assert!((mid.focus.x - 0.8).abs() < 1e-9);
        assert!((mid.focus.y - 0.4).abs() < 1e-9);
    }

    #[test]
    fn pointer_engine_preserves_exact_click_anchor() {
        let track = PointerTrackFile {
            schema_version: 1,
            capture_width: 1920,
            capture_height: 1080,
            stop_trigger: StopTrigger::IslandButton,
            events: vec![
                PointerEventRecord {
                    time: 0.0,
                    location: NormalizedPoint { x: 0.1, y: 0.1 },
                    in_bounds: true,
                    kind: PointerEventKind::Move,
                    cursor_kind: Some(CursorKind::Arrow),
                },
                PointerEventRecord {
                    time: 0.5,
                    location: NormalizedPoint { x: 0.65, y: 0.42 },
                    in_bounds: true,
                    kind: PointerEventKind::LeftClick,
                    cursor_kind: Some(CursorKind::Hand),
                },
                PointerEventRecord {
                    time: 1.0,
                    location: NormalizedPoint { x: 0.9, y: 0.8 },
                    in_bounds: true,
                    kind: PointerEventKind::Move,
                    cursor_kind: Some(CursorKind::Arrow),
                },
            ],
        };
        let clips = vec![TimelineClip {
            id: "c1".into(),
            label: "c1".into(),
            source_start: 0.0,
            source_end: 1.0,
        }];
        let map = TimelineMap::new(&clips);
        let cfg = CursorConfig {
            style: CursorRenderStyle::System,
            scale: 1.35,
            smoothness: 0.7,
            click_ripple: true,
            click_effect: CursorClickEffect::Ring,
            auto_hide_idle: false,
        };
        let mut engine = PointerTrackEngine::new(&track, cfg.smoothness);
        let eval = engine.evaluate_at_output(0.5, &map, &cfg);
        assert!((eval.position.x - 0.65).abs() < 1e-9);
        assert!((eval.position.y - 0.42).abs() < 1e-9);
        assert!(eval.click_phase.is_some());
    }

    #[test]
    fn inverse_camera_transform_roundtrips_with_tilt() {
        let appearance = AppearanceConfig {
            background_id: BackgroundPresetId::Ocean,
            show_background: true,
            aspect_ratio: AspectRatioPreset::Ratio16x9,
            padding: 40.0,
            corner_radius: 16.0,
            shadow_intensity: 38.0,
            border_width: 0.0,
            border_color: "#FFFFFF".into(),
            frame_style: FrameStyle::Win11,
            tilt_3d: true,
        };
        let card = fit_card_rect(1920.0, 1080.0, 1920.0, 1080.0, 60.0, 45.0);
        let zoom = EvaluatedZoomState {
            scale: 1.6,
            focus: NormalizedPoint { x: 0.4, y: 0.6 },
        };
        let (im, it) = compute_inverse_camera_transform(1920.0, 1080.0, &appearance, zoom, card, 1.25);
        // Center pixel (960, 540) should map back to anchor point.
        let px = im[0] * 960.0 + im[1] * 540.0 + it[0];
        let py = im[2] * 960.0 + im[3] * 540.0 + it[1];
        assert!(px > 0.0 && px < 1920.0);
        assert!(py > 0.0 && py < 1080.0);
    }

    fn multiply_mat3(a: &[f64; 9], b: &[f64; 9]) -> [f64; 9] {
        [
            a[0] * b[0] + a[1] * b[3] + a[2] * b[6],
            a[0] * b[1] + a[1] * b[4] + a[2] * b[7],
            a[0] * b[2] + a[1] * b[5] + a[2] * b[8],
            a[3] * b[0] + a[4] * b[3] + a[5] * b[6],
            a[3] * b[1] + a[4] * b[4] + a[5] * b[7],
            a[3] * b[2] + a[4] * b[5] + a[5] * b[8],
            a[6] * b[0] + a[7] * b[3] + a[8] * b[6],
            a[6] * b[1] + a[7] * b[4] + a[8] * b[7],
            a[6] * b[2] + a[7] * b[5] + a[8] * b[8],
        ]
    }

    #[test]
    fn motion_3d_presets_clamping_and_auto_offset_zeroing() {
        assert_eq!(get_motion_3d_max_angle(Some(Motion3DIntensity::Subtle)), 7.0);
        assert_eq!(get_motion_3d_max_angle(Some(Motion3DIntensity::Default)), 13.0);
        assert_eq!(get_motion_3d_max_angle(Some(Motion3DIntensity::Strong)), 20.0);
        assert_eq!(get_motion_3d_max_angle(None), 13.0);

        let base_clip = ZoomClip {
            id: "z-3d".into(),
            start_time: 0.0,
            end_time: 4.0,
            enter_duration: 1.0,
            exit_duration: 1.0,
            scale: 1.0, // Pure 3D perspective at 1.00x
            mode: ZoomFocusMode::Auto,
            focus: NormalizedPoint { x: 0.25, y: 0.25 },
            origin: ZoomOrigin::Manual,
            easing: ZoomEasing::Linear,
            motion_type: Some(ZoomMotionType::ThreeD),
            intensity: Some(Motion3DIntensity::Default),
            tilt_preset: Some(Motion3DTiltPreset::Left),
            rotate_x: None,
            rotate_y: None,
            rotate_z: None,
            offset_x: Some(0.25),
            offset_y: Some(-0.25),
        };

        let left = compute_motion_3d_target_angles(&base_clip, NormalizedPoint { x: 0.5, y: 0.5 });
        assert!((left.rotate_x - 13.0 * 0.14).abs() < 1e-9);
        assert!((left.rotate_y - 13.0 * 0.85).abs() < 1e-9);
        assert!((left.rotate_z).abs() < 1e-9);

        let custom_clip = ZoomClip {
            tilt_preset: Some(Motion3DTiltPreset::Custom),
            rotate_x: Some(40.0),
            rotate_y: Some(-99.0),
            rotate_z: Some(22.0),
            ..base_clip.clone()
        };
        let clamped = compute_motion_3d_target_angles(&custom_clip, NormalizedPoint { x: 0.5, y: 0.5 });
        assert_eq!(
            clamped,
            EulerAngles3D {
                rotate_x: 25.0,
                rotate_y: -25.0,
                rotate_z: 15.0,
            }
        );

        // mode == Auto must zero manual offsets even when offset_x/offset_y are provided.
        let eval_auto = evaluate_zoom_motion_state(&[custom_clip.clone()], 0.5, Some(NormalizedPoint { x: 0.6, y: 0.4 }));
        assert!((eval_auto.scale - 1.0).abs() < 1e-9);
        assert!((eval_auto.progress - 0.5).abs() < 1e-9);
        assert!((eval_auto.rotate_x - 12.5).abs() < 1e-9);
        assert!((eval_auto.rotate_y - (-12.5)).abs() < 1e-9);
        assert!((eval_auto.rotate_z - 7.5).abs() < 1e-9);
        assert_eq!(eval_auto.offset_x, 0.0);
        assert_eq!(eval_auto.offset_y, 0.0);

        // mode == Fixed clamps manual offsets to [-0.35, 0.35] and interpolates by progress.
        let fixed_clip = ZoomClip {
            mode: ZoomFocusMode::Fixed,
            offset_x: Some(0.9),
            offset_y: Some(-0.8),
            ..custom_clip
        };
        let eval_fixed = evaluate_zoom_motion_state(&[fixed_clip], 0.5, None);
        assert!((eval_fixed.offset_x - 0.35 * 0.5).abs() < 1e-9);
        assert!((eval_fixed.offset_y - (-0.35 * 0.5)).abs() < 1e-9);
    }

    #[test]
    fn homography_degenerates_to_exact_2d_affine_and_matches_ts_golden_vector() {
        // 1. 2D mode exact affine inverse check
        let params_2d = CardHomographyParams {
            width: 1920.0,
            height: 1080.0,
            scale: 1.6,
            anchor_x: 480.0,
            anchor_y: 270.0,
            rotate_x: 0.0,
            rotate_y: 0.0,
            rotate_z: 0.0,
            offset_x: 0.1,
            offset_y: -0.05,
        };
        let h_2d = compute_card_homography(&params_2d);
        assert_eq!(h_2d[6], 0.0);
        assert_eq!(h_2d[7], 0.0);
        assert_eq!(h_2d[8], 1.0);

        let h_2d_inv = compute_card_homography_inverse(&params_2d);
        assert_eq!(h_2d_inv[6], 0.0);
        assert_eq!(h_2d_inv[7], 0.0);
        assert_eq!(h_2d_inv[8], 1.0);
        assert!((h_2d_inv[0] - 1.0 / 1.6).abs() < 1e-12);
        assert!((h_2d_inv[4] - 1.0 / 1.6).abs() < 1e-12);

        // 2. Golden cross-language reference vector (shared identically with TS zoomInterpolator.test.ts)
        let golden_h: [f64; 9] = [
            1.637433095058764,
            0.024800754039224646,
            167.33591078120264,
            0.016660728433764177,
            1.6114656207909333,
            96.90713273824127,
            0.00004591667944539035,
            0.000024810539172725535,
            0.9712611482895768,
        ];
        let golden_h_inv: [f64; 9] = [
            0.6137348443154208,
            -0.007829540152414924,
            -104.95749886049991,
            -0.0046075835635891495,
            0.6215666202800662,
            -61.22269473019014,
            -0.00002889681063411985,
            -0.000015507566139197943,
            1.036115023923922,
        ];

        let clip = ZoomClip {
            id: "z-golden".into(),
            start_time: 0.0,
            end_time: 4.0,
            enter_duration: 1.0,
            exit_duration: 1.0,
            scale: 1.6,
            mode: ZoomFocusMode::Fixed,
            focus: NormalizedPoint { x: 0.25, y: 0.25 },
            origin: ZoomOrigin::Manual,
            easing: ZoomEasing::Linear,
            motion_type: Some(ZoomMotionType::ThreeD),
            intensity: Some(Motion3DIntensity::Default),
            tilt_preset: Some(Motion3DTiltPreset::Auto),
            rotate_x: None,
            rotate_y: None,
            rotate_z: None,
            offset_x: None,
            offset_y: None,
        };
        let angles = compute_motion_3d_target_angles(&clip, NormalizedPoint { x: 0.25, y: 0.25 });
        let progress = 0.75;
        let params_3d = CardHomographyParams {
            width: 1920.0,
            height: 1080.0,
            scale: 1.6,
            anchor_x: 480.0,
            anchor_y: 270.0,
            rotate_x: angles.rotate_x * progress,
            rotate_y: angles.rotate_y * progress,
            rotate_z: angles.rotate_z * progress,
            offset_x: 0.0,
            offset_y: 0.0,
        };

        let h = compute_card_homography(&params_3d);
        let h_inv = compute_card_homography_inverse(&params_3d);
        for i in 0..9 {
            assert!(
                (h[i] - golden_h[i]).abs() <= 1e-6,
                "H[{i}] mismatch: rust={}, ts={}",
                h[i],
                golden_h[i]
            );
            assert!(
                (h_inv[i] - golden_h_inv[i]).abs() <= 1e-6,
                "H_inv[{i}] mismatch: rust={}, ts={}",
                h_inv[i],
                golden_h_inv[i]
            );
        }

        // H * H^-1 == I
        let prod = multiply_mat3(&h, &h_inv);
        let identity = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        for i in 0..9 {
            assert!((prod[i] - identity[i]).abs() < 1e-9);
        }

        // 4 corners forward + inverse roundtrip error < 1e-4 px
        for (px, py) in [
            (0.0, 0.0),
            (1920.0, 0.0),
            (1920.0, 1080.0),
            (0.0, 1080.0),
        ] {
            let (ox, oy, _) = project_point_by_homography(&h, px, py);
            let (rx, ry, _) = project_point_by_homography(&h_inv, ox, oy);
            assert!((rx - px).abs() < 1e-4);
            assert!((ry - py).abs() < 1e-4);
        }

        // Singular matrix fallback safety
        assert!(invert_mat3(&[0.0; 9]).is_none());
        let safe_inv = compute_card_homography_inverse(&CardHomographyParams {
            scale: 0.0,
            ..params_3d
        });
        assert!(safe_inv.iter().all(|v| v.is_finite()));
        assert_eq!(safe_inv[6], 0.0);
        assert_eq!(safe_inv[7], 0.0);
        assert_eq!(safe_inv[8], 1.0);
    }

    #[test]
    fn inverse_camera_homography_covers_2d_legacy_tilt_and_3d_paths() {
        let card = fit_card_rect(1920.0, 1080.0, 1920.0, 1080.0, 60.0, 45.0);
        let mut appearance = AppearanceConfig {
            background_id: BackgroundPresetId::Ocean,
            show_background: true,
            aspect_ratio: AspectRatioPreset::Ratio16x9,
            padding: 60.0,
            corner_radius: 16.0,
            shadow_intensity: 30.0,
            border_width: 0.0,
            border_color: "#FFFFFF".into(),
            frame_style: FrameStyle::Win11,
            tilt_3d: false,
        };

        // 1. Standard 2D path matches legacy 2x3 inverse transform
        let zoom_2d = EvaluatedZoomMotionState {
            scale: 1.5,
            focus: NormalizedPoint { x: 0.4, y: 0.6 },
            progress: 1.0,
            motion_type: ZoomMotionType::TwoD,
            rotate_x: 0.0,
            rotate_y: 0.0,
            rotate_z: 0.0,
            offset_x: 0.0,
            offset_y: 0.0,
        };
        let (im, it) = compute_inverse_camera_transform(
            1920.0,
            1080.0,
            &appearance,
            EvaluatedZoomState {
                scale: zoom_2d.scale,
                focus: zoom_2d.focus,
            },
            card,
            1.25,
        );
        let h2d = compute_inverse_camera_homography(1920.0, 1080.0, &appearance, zoom_2d, card, 1.25);
        assert_eq!(h2d[6], 0.0);
        assert_eq!(h2d[7], 0.0);
        assert_eq!(h2d[8], 1.0);
        assert!((h2d[0] as f32 - im[0]).abs() < 1e-5);
        assert!((h2d[1] as f32 - im[1]).abs() < 1e-5);
        assert!((h2d[2] as f32 - it[0]).abs() < 1e-3);
        assert!((h2d[3] as f32 - im[2]).abs() < 1e-5);
        assert!((h2d[4] as f32 - im[3]).abs() < 1e-5);
        assert!((h2d[5] as f32 - it[1]).abs() < 1e-3);

        // 2. Legacy tilt_3d compatibility path keeps bottom row [0, 0, 1]
        appearance.tilt_3d = true;
        let (im_tilt, it_tilt) = compute_inverse_camera_transform(
            1920.0,
            1080.0,
            &appearance,
            EvaluatedZoomState {
                scale: zoom_2d.scale,
                focus: zoom_2d.focus,
            },
            card,
            1.25,
        );
        let h_tilt = compute_inverse_camera_homography(1920.0, 1080.0, &appearance, zoom_2d, card, 1.25);
        assert_eq!(h_tilt[6], 0.0);
        assert_eq!(h_tilt[7], 0.0);
        assert_eq!(h_tilt[8], 1.0);
        assert!((h_tilt[0] as f32 - im_tilt[0]).abs() < 1e-5);
        assert!((h_tilt[1] as f32 - im_tilt[1]).abs() < 1e-5);
        assert!((h_tilt[2] as f32 - it_tilt[0]).abs() < 1e-3);

        // 3. True 3D perspective path produces non-zero projective terms (h20 / h21)
        let zoom_3d = EvaluatedZoomMotionState {
            scale: 1.0,
            focus: NormalizedPoint { x: 0.3, y: 0.4 },
            progress: 1.0,
            motion_type: ZoomMotionType::ThreeD,
            rotate_x: 10.0,
            rotate_y: -15.0,
            rotate_z: 2.0,
            offset_x: 0.0,
            offset_y: 0.0,
        };
        let h3d = compute_inverse_camera_homography(1920.0, 1080.0, &appearance, zoom_3d, card, 1.25);
        assert!(h3d[6].abs() > 1e-7 || h3d[7].abs() > 1e-7);
    }
}

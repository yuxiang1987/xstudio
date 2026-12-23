// Pure non-destructive timeline mapping and editing operations.
// Zero DOM, zero React, and zero @tauri-apps/* dependencies.
// Aligns with docs/TDD.md section 7.3 and docs/PRD.md section 4.4.

import type { ProjectSchema, TimelineClip, ZoomClip, ZoomMotionType } from './types';
import { MAX_ZOOM_TRANSITION_RATIO } from './zoomInterpolator';

export const MIN_CLIP_DURATION = 0.6;
export const MIN_ZOOM_DURATION = 0.6;
export const DEFAULT_MANUAL_ZOOM_DURATION = 2.8;
export const DEFAULT_MANUAL_ZOOM_SCALE = 1.6;
export const DEFAULT_SNAP_THRESHOLD_PX = 8;
const TIMELINE_EPSILON = 1e-6;

export type ZoomSpeedPresetId = 'slow' | 'medium' | 'fast' | 'veryFast';

export interface ZoomSpeedPreset {
  id: ZoomSpeedPresetId;
  label: string;
  durationSec: number;
}

export const ZOOM_SPEED_PRESETS: readonly ZoomSpeedPreset[] = [
  { id: 'slow', label: '慢', durationSec: 1.1 },
  { id: 'medium', label: '中', durationSec: 0.7 },
  { id: 'fast', label: '快', durationSec: 0.45 },
  { id: 'veryFast', label: '极快', durationSec: 0.25 },
] as const;

export function computeClampedTransitionDuration(
  zoom: Pick<ZoomClip, 'startTime' | 'endTime'>,
  presetSec: number,
): number {
  const duration = Math.max(0, zoom.endTime - zoom.startTime);
  const maxPhase = Number((duration * MAX_ZOOM_TRANSITION_RATIO).toFixed(2));
  return Math.min(Math.max(0, presetSec), maxPhase);
}

export function buildZoomMotionSwitchPatch(
  zoom: ZoomClip,
  nextType: ZoomMotionType,
): Partial<ZoomClip> {
  if (nextType === '3d') {
    return {
      motionType: '3d',
      intensity: zoom.intensity ?? 'default',
      tiltPreset: zoom.tiltPreset ?? 'auto',
      rotateX: zoom.rotateX ?? 0,
      rotateY: zoom.rotateY ?? 0,
      rotateZ: zoom.rotateZ ?? 0,
      offsetX: zoom.offsetX ?? 0,
      offsetY: zoom.offsetY ?? 0,
    };
  }
  return {
    motionType: '2d',
  };
}

export function convertAllZoomsMotionType(
  project: ProjectSchema,
  nextType: ZoomMotionType,
): ProjectSchema {
  if (project.zooms.length === 0) {
    return project;
  }
  let changed = false;
  const nextZooms = project.zooms.map((zoom) => {
    const currentType: ZoomMotionType = zoom.motionType ?? '2d';
    const patch = buildZoomMotionSwitchPatch(zoom, nextType);
    if (
      currentType === nextType &&
      (nextType === '2d' ||
        (zoom.intensity !== undefined &&
          zoom.tiltPreset !== undefined &&
          zoom.rotateX !== undefined &&
          zoom.rotateY !== undefined &&
          zoom.rotateZ !== undefined &&
          zoom.offsetX !== undefined &&
          zoom.offsetY !== undefined))
    ) {
      return zoom;
    }
    changed = true;
    return { ...zoom, ...patch };
  });
  if (!changed) {
    return project;
  }
  return {
    ...project,
    zooms: nextZooms,
  };
}

export interface TimelineSegment {
  clipId: string;
  clipIndex: number;
  label: string;
  sourceStart: number;
  sourceEnd: number;
  outputStart: number;
  outputEnd: number;
  duration: number;
}

export interface OutputToSourceResult {
  clipId: string;
  clipIndex: number;
  sourceTime: number;
  segment: TimelineSegment;
}

export type SplitClipResult =
  | {
      ok: true;
      project: ProjectSchema;
      leftClipId: string;
      rightClipId: string;
      sourceMid: number;
    }
  | {
      ok: false;
      reason: 'clip_not_found' | 'too_short';
      message: string;
    };

export type RippleDeleteResult =
  | {
      ok: true;
      project: ProjectSchema;
      deletedDuration: number;
      nextSelectedClipId: string | null;
    }
  | {
      ok: false;
      reason: 'clip_not_found' | 'last_clip';
      message: string;
    };

export type AddZoomResult =
  | {
      ok: true;
      project: ProjectSchema;
      zoom: ZoomClip;
    }
  | {
      ok: false;
      reason: 'inside_existing' | 'insufficient_space';
      message: string;
      existingZoomId?: string;
    };

function roundTime(value: number): number {
  return Math.round(value * 1_000_000) / 1_000_000;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

/**
 * Bidirectional mapping between contiguous output timeline time and source clip time.
 * `outputToSource` runs in O(log N) via binary search; `sourceToOutput` runs in O(1) via Map.
 */
export class TimelineMap {
  readonly segments: readonly TimelineSegment[];
  readonly totalDuration: number;
  private readonly byClipId: Map<string, TimelineSegment>;

  constructor(clips: readonly TimelineClip[]) {
    const segments: TimelineSegment[] = [];
    const byClipId = new Map<string, TimelineSegment>();
    let cursor = 0;

    for (let i = 0; i < clips.length; i += 1) {
      const clip = clips[i];
      const duration = Math.max(0, clip.sourceEnd - clip.sourceStart);
      if (duration <= 0) {
        continue;
      }
      const segment: TimelineSegment = {
        clipId: clip.id,
        clipIndex: i,
        label: clip.label,
        sourceStart: clip.sourceStart,
        sourceEnd: clip.sourceEnd,
        outputStart: cursor,
        outputEnd: cursor + duration,
        duration,
      };
      segments.push(segment);
      byClipId.set(clip.id, segment);
      cursor += duration;
    }

    this.segments = segments;
    this.totalDuration = cursor;
    this.byClipId = byClipId;
  }

  findSegmentAtOutput(outputTime: number): TimelineSegment | null {
    const count = this.segments.length;
    if (count === 0) {
      return null;
    }

    const clamped = clamp(outputTime, 0, this.totalDuration);
    let low = 0;
    let high = count - 1;

    while (low <= high) {
      const mid = (low + high) >>> 1;
      const seg = this.segments[mid];
      if (clamped < seg.outputStart) {
        high = mid - 1;
      } else if (clamped >= seg.outputEnd && mid < count - 1) {
        low = mid + 1;
      } else {
        return seg;
      }
    }

    return this.segments[count - 1];
  }

  outputToSource(outputTime: number): OutputToSourceResult | null {
    const segment = this.findSegmentAtOutput(outputTime);
    if (!segment) {
      return null;
    }
    const clampedOutput = clamp(outputTime, segment.outputStart, segment.outputEnd);
    const sourceTime = clamp(
      segment.sourceStart + (clampedOutput - segment.outputStart),
      segment.sourceStart,
      segment.sourceEnd,
    );
    return {
      clipId: segment.clipId,
      clipIndex: segment.clipIndex,
      sourceTime,
      segment,
    };
  }

  sourceToOutput(clipId: string, sourceTime: number): number | null {
    const segment = this.byClipId.get(clipId);
    if (!segment) {
      return null;
    }
    if (
      sourceTime < segment.sourceStart - TIMELINE_EPSILON ||
      sourceTime > segment.sourceEnd + TIMELINE_EPSILON
    ) {
      return null;
    }
    const clampedSource = clamp(sourceTime, segment.sourceStart, segment.sourceEnd);
    return segment.outputStart + (clampedSource - segment.sourceStart);
  }
}

export function getSegmentByClipId(
  map: TimelineMap,
  clipId: string,
): TimelineSegment | null {
  for (const seg of map.segments) {
    if (seg.clipId === clipId) {
      return seg;
    }
  }
  return null;
}

export function splitClipAt(
  project: ProjectSchema,
  clipId: string,
  outputSplitTime: number,
  newClipId?: string,
): SplitClipResult {
  const map = new TimelineMap(project.clips);
  const segment = getSegmentByClipId(map, clipId);
  if (!segment) {
    return { ok: false, reason: 'clip_not_found', message: '未找到目标视频片段' };
  }

  const leftDuration = outputSplitTime - segment.outputStart;
  const rightDuration = segment.outputEnd - outputSplitTime;
  if (
    leftDuration < MIN_CLIP_DURATION - TIMELINE_EPSILON ||
    rightDuration < MIN_CLIP_DURATION - TIMELINE_EPSILON
  ) {
    return {
      ok: false,
      reason: 'too_short',
      message: '切口过近，片段最短保留 0.6 秒',
    };
  }

  const sourceMid = roundTime(segment.sourceStart + leftDuration);
  const original = project.clips[segment.clipIndex];
  const rightId =
    newClipId ?? `${original.id}-part-${Date.now()}-${project.clips.length + 1}`;

  const leftClip: TimelineClip = {
    ...original,
    sourceEnd: sourceMid,
  };
  const rightClip: TimelineClip = {
    id: rightId,
    label: `${original.label} (2)`,
    sourceStart: sourceMid,
    sourceEnd: original.sourceEnd,
  };

  const nextClips = [
    ...project.clips.slice(0, segment.clipIndex),
    leftClip,
    rightClip,
    ...project.clips.slice(segment.clipIndex + 1),
  ];

  return {
    ok: true,
    project: {
      ...project,
      clips: nextClips,
    },
    leftClipId: leftClip.id,
    rightClipId: rightClip.id,
    sourceMid,
  };
}

export function rippleDeleteClip(
  project: ProjectSchema,
  clipId: string,
): RippleDeleteResult {
  if (project.clips.length <= 1) {
    return {
      ok: false,
      reason: 'last_clip',
      message: '至少保留一段主轨道画面',
    };
  }

  const map = new TimelineMap(project.clips);
  const segment = getSegmentByClipId(map, clipId);
  if (!segment) {
    return { ok: false, reason: 'clip_not_found', message: '未找到目标视频片段' };
  }

  const delStart = segment.outputStart;
  const delEnd = segment.outputEnd;
  const delta = delEnd - delStart;

  const nextClips = project.clips.filter((_, idx) => idx !== segment.clipIndex);

  const nextZooms: ZoomClip[] = [];
  for (const zoom of project.zooms) {
    if (zoom.endTime <= delStart + TIMELINE_EPSILON) {
      nextZooms.push({ ...zoom });
      continue;
    }
    if (zoom.startTime >= delEnd - TIMELINE_EPSILON) {
      nextZooms.push({
        ...zoom,
        startTime: roundTime(Math.max(0, zoom.startTime - delta)),
        endTime: roundTime(Math.max(0, zoom.endTime - delta)),
      });
      continue;
    }
    if (
      zoom.startTime >= delStart - TIMELINE_EPSILON &&
      zoom.endTime <= delEnd + TIMELINE_EPSILON
    ) {
      continue;
    }

    const overlapStart = Math.max(zoom.startTime, delStart);
    const overlapEnd = Math.min(zoom.endTime, delEnd);
    const overlap = Math.max(0, overlapEnd - overlapStart);
    const remaining = zoom.endTime - zoom.startTime - overlap;
    if (remaining < MIN_ZOOM_DURATION - TIMELINE_EPSILON) {
      continue;
    }

    const nextStart = zoom.startTime < delStart ? zoom.startTime : delStart;
    nextZooms.push({
      ...zoom,
      startTime: roundTime(nextStart),
      endTime: roundTime(nextStart + remaining),
    });
  }

  const nextSelectedIndex = Math.min(segment.clipIndex, nextClips.length - 1);
  return {
    ok: true,
    project: {
      ...project,
      clips: nextClips,
      zooms: nextZooms,
    },
    deletedDuration: delta,
    nextSelectedClipId: nextClips[nextSelectedIndex]?.id ?? null,
  };
}

export function addManualZoomClip(
  project: ProjectSchema,
  outputTime: number,
  newZoomId?: string,
  motionType: ZoomMotionType = '2d',
): AddZoomResult {
  const map = new TimelineMap(project.clips);
  const startTime = roundTime(clamp(outputTime, 0, map.totalDuration));

  for (const zoom of project.zooms) {
    if (startTime >= zoom.startTime - TIMELINE_EPSILON && startTime <= zoom.endTime + TIMELINE_EPSILON) {
      return {
        ok: false,
        reason: 'inside_existing',
        existingZoomId: zoom.id,
        message: '播放头位于已有缩放块内，已自动选中',
      };
    }
  }

  let nextZoomStart = map.totalDuration;
  for (const zoom of project.zooms) {
    if (zoom.startTime > startTime && zoom.startTime < nextZoomStart) {
      nextZoomStart = zoom.startTime;
    }
  }

  const available = nextZoomStart - startTime;
  if (available < MIN_ZOOM_DURATION - TIMELINE_EPSILON) {
    return {
      ok: false,
      reason: 'insufficient_space',
      message: '当前区间空间不足，至少需要 0.6 秒',
    };
  }

  const endTime = roundTime(Math.min(nextZoomStart, startTime + DEFAULT_MANUAL_ZOOM_DURATION));
  const zoom: ZoomClip = {
    id: newZoomId ?? `zoom-${Date.now()}-${project.zooms.length + 1}`,
    startTime,
    endTime,
    enterDuration: 0.7,
    exitDuration: 0.7,
    scale: DEFAULT_MANUAL_ZOOM_SCALE,
    mode: 'auto',
    focus: { x: 0.5, y: 0.5 },
    origin: 'manual',
    easing: 'spring',
    motionType,
    ...(motionType === '3d'
      ? {
          intensity: 'default' as const,
          tiltPreset: 'auto' as const,
          rotateX: 0,
          rotateY: 0,
          rotateZ: 0,
          offsetX: 0,
          offsetY: 0,
        }
      : {}),
  };

  const nextZooms = [...project.zooms, zoom].sort((a, b) => a.startTime - b.startTime);
  return {
    ok: true,
    project: {
      ...project,
      zooms: nextZooms,
    },
    zoom,
  };
}

export function removeZoomClip(
  project: ProjectSchema,
  zoomId: string,
): ProjectSchema | null {
  const nextZooms = project.zooms.filter((z) => z.id !== zoomId);
  if (nextZooms.length === project.zooms.length) {
    return null;
  }
  return {
    ...project,
    zooms: nextZooms,
  };
}

export function resizeZoomClip(
  project: ProjectSchema,
  zoomId: string,
  edge: 'start' | 'end',
  candidateSec: number,
): ProjectSchema | null {
  const index = project.zooms.findIndex((z) => z.id === zoomId);
  if (index === -1) {
    return null;
  }

  const totalDuration = new TimelineMap(project.clips).totalDuration;
  if (totalDuration < MIN_ZOOM_DURATION - TIMELINE_EPSILON) {
    return null;
  }

  const target = project.zooms[index];
  let prevEnd = 0;
  let nextStart = totalDuration;
  for (const zoom of project.zooms) {
    if (zoom.id === zoomId) continue;
    if (zoom.endTime <= target.startTime + TIMELINE_EPSILON && zoom.endTime > prevEnd) {
      prevEnd = zoom.endTime;
    }
    if (zoom.startTime >= target.endTime - TIMELINE_EPSILON && zoom.startTime < nextStart) {
      nextStart = zoom.startTime;
    }
  }

  let nextStartTime = target.startTime;
  let nextEndTime = target.endTime;

  if (edge === 'start') {
    const maxStart = Math.max(prevEnd, Math.min(target.endTime - MIN_ZOOM_DURATION, totalDuration - MIN_ZOOM_DURATION));
    nextStartTime = roundTime(clamp(candidateSec, prevEnd, maxStart));
    if (nextEndTime - nextStartTime < MIN_ZOOM_DURATION - TIMELINE_EPSILON) {
      nextStartTime = roundTime(Math.max(prevEnd, nextEndTime - MIN_ZOOM_DURATION));
    }
  } else {
    const minEnd = Math.min(nextStart, target.startTime + MIN_ZOOM_DURATION);
    nextEndTime = roundTime(clamp(candidateSec, minEnd, nextStart));
    if (nextEndTime - nextStartTime < MIN_ZOOM_DURATION - TIMELINE_EPSILON) {
      nextEndTime = roundTime(Math.min(nextStart, nextStartTime + MIN_ZOOM_DURATION));
    }
  }

  if (
    Math.abs(nextStartTime - target.startTime) <= TIMELINE_EPSILON &&
    Math.abs(nextEndTime - target.endTime) <= TIMELINE_EPSILON
  ) {
    return null;
  }

  const nextZooms = project.zooms.map((z) =>
    z.id === zoomId ? { ...z, startTime: nextStartTime, endTime: nextEndTime } : z,
  );
  return {
    ...project,
    zooms: nextZooms,
  };
}

export function snapTimelineTime(
  candidateSec: number,
  anchors: readonly number[],
  pxPerSec: number,
  snapEnabled: boolean,
  bypassSnap: boolean,
  thresholdPx: number = DEFAULT_SNAP_THRESHOLD_PX,
): number {
  if (!snapEnabled || bypassSnap || pxPerSec <= 0 || anchors.length === 0) {
    return candidateSec;
  }

  let bestAnchor = candidateSec;
  let bestDistancePx = Infinity;

  for (const anchor of anchors) {
    const distancePx = Math.abs(anchor - candidateSec) * pxPerSec;
    if (distancePx <= thresholdPx + TIMELINE_EPSILON && distancePx < bestDistancePx) {
      bestDistancePx = distancePx;
      bestAnchor = anchor;
    }
  }

  return bestAnchor;
}

export function computeZoomAnchorScrollLeft(
  scrollLeft: number,
  anchorOffsetX: number,
  oldPxPerSec: number,
  newPxPerSec: number,
): number {
  if (oldPxPerSec <= 0 || newPxPerSec <= 0) {
    return Math.max(0, scrollLeft);
  }
  const anchorTime = (scrollLeft + anchorOffsetX) / oldPxPerSec;
  return Math.max(0, Math.round(anchorTime * newPxPerSec - anchorOffsetX));
}

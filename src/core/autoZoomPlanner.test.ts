// @ts-expect-error -- @types/bun is not installed in package.json (read-only in P1-T3).
import { describe, expect, test } from 'bun:test';
import {
  ACTIVITY_TAIL_DURATION,
  DEFAULT_AUTO_ZOOM_OPTIONS,
  MIN_ZOOM_CLIP_DURATION,
  STOP_CLICK_TAIL_WINDOW,
  planAutoZooms,
} from './autoZoomPlanner';
import { BoundedLruCache } from './lruCache';
import {
  computeEffectiveZoomDurations,
  evaluateZoomClipProgress,
  evaluateZoomEasing,
  evaluateZoomState,
} from './zoomInterpolator';
import type { PointerEventRecord, PointerTrackFile, StopTrigger, TimelineClip } from './types';

function makeTrack(events: PointerEventRecord[], stopTrigger: StopTrigger = 'hotkey'): PointerTrackFile {
  return {
    schemaVersion: 1,
    captureWidth: 1920,
    captureHeight: 1080,
    stopTrigger,
    events,
  };
}

function makeClick(
  time: number,
  x: number,
  y: number,
  inBounds = true,
  kind: 'leftClick' | 'rightClick' = 'leftClick',
): PointerEventRecord {
  return { time, location: { x, y }, inBounds, kind };
}

function makeMove(time: number, x: number, y: number, inBounds = true): PointerEventRecord {
  return { time, location: { x, y }, inBounds, kind: 'move' };
}

const fullClip: TimelineClip = { id: 'c1', label: 'Clip 1', sourceStart: 0, sourceEnd: 20 };

describe('autoZoomPlanner', () => {
  test('filters out-of-bounds clicks', () => {
    const track = makeTrack([
      makeClick(2.0, 0.5, 0.5, false),
      makeClick(5.0, 0.2, 0.8, false, 'rightClick'),
    ]);
    expect(planAutoZooms(track, [fullClip])).toEqual([]);
  });

  test('freezes default auto-zoom baseline constants from P2-DEMO-REVIEW', () => {
    expect(DEFAULT_AUTO_ZOOM_OPTIONS).toEqual({
      zoomScale: 1.6,
      enterDuration: 0.7,
      holdDuration: 0.9,
      exitDuration: 0.7,
      clickGroupGap: 1.4,
      safeInset: 0.12,
      easing: 'spring',
    });
    expect(ACTIVITY_TAIL_DURATION).toBe(0.55);
    expect(MIN_ZOOM_CLIP_DURATION).toBe(0.6);
    expect(STOP_CLICK_TAIL_WINDOW).toBe(0.3);
  });

  test('removes latest raw click only when stopTrigger is islandButton within 0.30s tail window', () => {
    // 0.11s (Sample A) and exact 0.30s boundary before recordingEndTime = 20 are stripped for islandButton.
    for (const tailOffset of [0.11, 0.3]) {
      const tailClip: TimelineClip = { id: 'c-tail', label: 'Tail', sourceStart: 0, sourceEnd: 20 };
      const events = [
        makeClick(2.0, 0.4, 0.4),
        makeClick(20 - tailOffset, 0.7, 0.6),
      ];
      const islandResult = planAutoZooms(makeTrack(events, 'islandButton'), [tailClip]);
      expect(islandResult).toHaveLength(1);
      expect(islandResult[0].focus).toEqual({ x: 0.4, y: 0.4 });
    }

    // 0.31s, 3.39s (Sample B), 3.79s (Sample C), and 10.0s before recording end are kept.
    for (const tailOffset of [0.31, 3.39, 3.79, 10.0]) {
      const events = [
        makeClick(2.0, 0.4, 0.4),
        makeClick(20 - tailOffset, 0.7, 0.6),
      ];
      const keptResult = planAutoZooms(makeTrack(events, 'islandButton'), [fullClip]);
      expect(keptResult).toHaveLength(2);
      expect(keptResult[1].focus).toEqual({ x: 0.7, y: 0.6 });
    }

    // Non-islandButton triggers keep the latest click even 0.11s before recording end.
    const nearEndEvents = [
      makeClick(2.0, 0.4, 0.4),
      makeClick(19.89, 0.7, 0.6),
    ];
    for (const trigger of ['hotkey', 'targetClosed', 'lowDiskSpace'] as const) {
      const keptResult = planAutoZooms(makeTrack(nearEndEvents, trigger), [fullClip]);
      expect(keptResult).toHaveLength(2);
      expect(keptResult[1].focus).toEqual({ x: 0.7, y: 0.6 });
    }
  });

  test('uses lastEventTime as recording end baseline when lastEventTime exceeds maxSegmentSourceEnd', () => {
    // maxSegmentSourceEnd = 20, click at 19.89 (0.11s before segment end), but last move at 20.5 -> 0.61s > 0.3s (kept).
    const keptTrack = makeTrack(
      [
        makeClick(2.0, 0.4, 0.4),
        makeClick(19.89, 0.7, 0.6),
        makeMove(20.5, 0.72, 0.62),
      ],
      'islandButton',
    );
    const keptResult = planAutoZooms(keptTrack, [fullClip]);
    expect(keptResult).toHaveLength(2);
    expect(keptResult[1].focus).toEqual({ x: 0.7, y: 0.6 });

    // last move at 20.15 -> 20.15 - 19.89 = 0.26s <= 0.3s (stripped).
    const strippedTrack = makeTrack(
      [
        makeClick(2.0, 0.4, 0.4),
        makeClick(19.89, 0.7, 0.6),
        makeMove(20.15, 0.72, 0.62),
      ],
      'islandButton',
    );
    const strippedResult = planAutoZooms(strippedTrack, [fullClip]);
    expect(strippedResult).toHaveLength(1);
    expect(strippedResult[0].focus).toEqual({ x: 0.4, y: 0.4 });
  });

  test('does not drop earlier in-bounds click when latest raw islandButton click is out-of-bounds', () => {
    const track = makeTrack(
      [
        makeClick(2.0, 0.45, 0.45, true),
        makeClick(10.0, 0.99, 0.99, false),
      ],
      'islandButton',
    );
    const result = planAutoZooms(track, [fullClip]);
    expect(result).toHaveLength(1);
    expect(result[0].focus).toEqual({ x: 0.45, y: 0.45 });
  });

  test('outputs full [startTime, endTime] including exitDuration and clamps focus to safe inset', () => {
    const track = makeTrack([makeClick(3.0, 0.02, 0.98)]);
    const result = planAutoZooms(track, [fullClip]);
    expect(result).toHaveLength(1);

    const zoom = result[0];
    expect(zoom.startTime).toBeCloseTo(3.0 - DEFAULT_AUTO_ZOOM_OPTIONS.enterDuration, 10);
    // holdEndTime = 3.0 + 0.9 = 3.9; endTime = 3.9 + 0.7 = 4.6
    expect(zoom.endTime).toBeCloseTo(4.6, 10);
    expect(zoom.enterDuration).toBe(0.7);
    expect(zoom.exitDuration).toBe(0.7);
    expect(zoom.scale).toBe(1.6);
    expect(zoom.mode).toBe('auto');
    expect(zoom.easing).toBe('spring');
    expect(zoom.origin).toBe('automatic');
    expect(zoom.focus).toEqual({ x: 0.12, y: 0.88 });
  });

  test('groups close clicks spatially and splits wide spatial jumps within temporal window', () => {
    // zoomScale = 1.6 -> visibleExtent = 0.625 -> maxSpanX = 0.3125, maxSpanY = 0.4375
    const mergedTrack = makeTrack([
      makeClick(3.0, 0.3, 0.4),
      makeClick(4.0, 0.5, 0.6),
    ]);
    const merged = planAutoZooms(mergedTrack, [fullClip]);
    expect(merged).toHaveLength(1);
    expect(merged[0].focus.x).toBeCloseTo(0.4, 10);
    expect(merged[0].focus.y).toBeCloseTo(0.5, 10);
    // start = 2.3, holdEnd = 4.0 + 0.9 = 4.9, end = 5.6
    expect(merged[0].endTime).toBeCloseTo(5.6, 10);

    // Wide X span (0.7 > 0.3125) splits into two spatial clusters; because hold+exit overlaps next start, they fold.
    const wideTrack = makeTrack([
      makeClick(2.0, 0.15, 0.5),
      makeClick(3.0, 0.85, 0.5),
    ]);
    const wide = planAutoZooms(wideTrack, [fullClip]);
    expect(wide).toHaveLength(1);
    expect(wide[0].startTime).toBeCloseTo(1.3, 10);
    expect(wide[0].endTime).toBeCloseTo(4.6, 10);
  });

  test('extends holdEndTime across continuous in-bounds movement and folds adjacent envelopes', () => {
    const track = makeTrack([
      makeClick(2.0, 0.5, 0.5),
      makeMove(3.0, 0.52, 0.52, true),
      makeMove(4.2, 0.54, 0.52, true),
      makeMove(6.5, 0.56, 0.52, true), // gap 2.3 > 1.4, stops extension
    ]);
    const result = planAutoZooms(track, [fullClip]);
    expect(result).toHaveLength(1);
    // activityEndTime = 4.2 -> holdEndTime = 4.2 + 0.55 = 4.75 -> endTime = 4.75 + 0.7 = 5.45
    expect(result[0].endTime).toBeCloseTo(5.45, 10);
  });

  test('clamps independently across TimelineClips and drops fragments shorter than 0.60s', () => {
    // Click at 2.0 -> source [1.3, 3.6].
    // Segment 1: source [0, 3.0] -> output [0, 3.0], overlap [1.3, 3.0] -> len 1.7 (kept)
    // Segment 2: source [3.0, 3.5] -> output [3.0, 3.5], overlap [3.0, 3.5] -> len 0.5 < 0.6 (dropped)
    // Segment 3: source [5.0, 10.0] -> output [3.5, 8.5], click at 7.0 -> source [6.3, 8.6] -> output [4.8, 7.1] (kept)
    const clips: TimelineClip[] = [
      { id: 'c1', label: 'A', sourceStart: 0, sourceEnd: 3.0 },
      { id: 'c2', label: 'B', sourceStart: 3.0, sourceEnd: 3.5 },
      { id: 'c3', label: 'C', sourceStart: 5.0, sourceEnd: 10.0 },
    ];
    const track = makeTrack([
      makeClick(2.0, 0.4, 0.4),
      makeClick(7.0, 0.6, 0.6),
    ]);

    const result = planAutoZooms(track, clips);
    expect(result).toHaveLength(2);
    expect(result[0].startTime).toBeCloseTo(1.3, 10);
    expect(result[0].endTime).toBeCloseTo(3.0, 10);
    expect(result[1].startTime).toBeCloseTo(4.8, 10);
    expect(result[1].endTime).toBeCloseTo(7.1, 10);

    for (const zoom of result) {
      expect(zoom.endTime - zoom.startTime).toBeGreaterThanOrEqual(0.6);
    }
  });

  test('inherits default motionType option (2d by default, 3d with default spatial parameters)', () => {
    const track = makeTrack([makeClick(3.0, 0.5, 0.5)]);

    const zooms2D = planAutoZooms(track, [fullClip]);
    expect(zooms2D).toHaveLength(1);
    expect(zooms2D[0].motionType).toBe('2d');

    const zooms3D = planAutoZooms(track, [fullClip], { motionType: '3d' });
    expect(zooms3D).toHaveLength(1);
    expect(zooms3D[0]).toMatchObject({
      motionType: '3d',
      intensity: 'default',
      tiltPreset: 'auto',
      rotateX: 0,
      rotateY: 0,
      rotateZ: 0,
      offsetX: 0,
      offsetY: 0,
    });
  });
});

describe('zoomInterpolator & BoundedLruCache', () => {
  test('clamps enter and exit durations to 45% of clip length', () => {
    const shortClip = {
      startTime: 1.0,
      endTime: 1.6,
      enterDuration: 0.7,
      exitDuration: 0.7,
      easing: 'linear' as const,
    };
    const effective = computeEffectiveZoomDurations(shortClip);
    expect(effective.enterDuration).toBeCloseTo(0.27, 10);
    expect(effective.exitDuration).toBeCloseTo(0.27, 10);
    expect(evaluateZoomClipProgress(shortClip, 1.3)).toBe(1);
    expect(evaluateZoomClipProgress(shortClip, 1.0)).toBe(0);
    expect(evaluateZoomClipProgress(shortClip, 1.6)).toBe(0);
  });

  test('evaluates linear, cubic, and spring easings with exact endpoints', () => {
    for (const easing of ['linear', 'cubic', 'spring'] as const) {
      expect(evaluateZoomEasing(0, easing)).toBe(0);
      expect(evaluateZoomEasing(1, easing)).toBe(1);
      const mid = evaluateZoomEasing(0.5, easing);
      expect(mid).toBeGreaterThan(0);
      expect(mid).toBeLessThan(1.05);
    }

    const state = evaluateZoomState([], 1.0);
    expect(state).toEqual({
      scale: 1,
      focus: { x: 0.5, y: 0.5 },
      activeClip: null,
      progress: 0,
    });
  });

  test('BoundedLruCache evicts least recently used item when capacity is 2', () => {
    const cache = new BoundedLruCache<number, string>(2);
    cache.set(0.1, 'a');
    cache.set(0.2, 'b');
    expect(cache.get(0.1)).toBe('a'); // refresh 0.1
    cache.set(0.3, 'c'); // evicts 0.2
    expect(cache.has(0.2)).toBe(false);
    expect(cache.get(0.1)).toBe('a');
    expect(cache.get(0.3)).toBe('c');
    expect(cache.size).toBe(2);
  });
});

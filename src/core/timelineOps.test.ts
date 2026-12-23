// @ts-expect-error -- @types/bun is not installed in package.json.
import { describe, expect, test } from 'bun:test';
import { HistoryStack } from './historyStack';
import {
  addManualZoomClip,
  buildZoomMotionSwitchPatch,
  computeClampedTransitionDuration,
  computeZoomAnchorScrollLeft,
  convertAllZoomsMotionType,
  resizeZoomClip,
  rippleDeleteClip,
  snapTimelineTime,
  splitClipAt,
  TimelineMap,
  ZOOM_SPEED_PRESETS,
} from './timelineOps';
import type { ProjectSchema } from './types';

function makeProject(overrides: Partial<ProjectSchema> = {}): ProjectSchema {
  return {
    schemaVersion: 1,
    projectId: 'proj-1',
    title: 'Test',
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
    sourceMedia: {
      videoFile: 'raw_screen.mp4',
      systemAudioFile: null,
      micAudioFile: null,
      pointerFile: 'pointer.json',
      waveformFile: null,
      width: 1920,
      height: 1080,
      fps: 60,
      durationSec: 10,
      hasSystemAudio: false,
      hasMicAudio: false,
    },
    clips: [{ id: 'c1', label: 'Clip 1', sourceStart: 0, sourceEnd: 10 }],
    zooms: [],
    appearance: {
      backgroundId: 'ocean',
      aspectRatio: '16:9',
      padding: 40,
      cornerRadius: 12,
      shadowIntensity: 40,
      frameStyle: 'none',
      tilt3D: false,
    },
    cursor: {
      style: 'system',
      scale: 1,
      smoothness: 0.5,
      clickRipple: true,
      autoHideIdle: false,
    },
    audioMix: {
      systemVolume: 100,
      micVolume: 100,
      duckingEnabled: false,
    },
    exportPreset: {
      format: 'mp4_h264',
      resolution: '1080p',
      fps: 60,
    },
    ...overrides,
  };
}

describe('TimelineMap', () => {
  test('maps outputToSource and sourceToOutput across non-contiguous clips', () => {
    const map = new TimelineMap([
      { id: 'c1', label: 'A', sourceStart: 1, sourceEnd: 4 },
      { id: 'c2', label: 'B', sourceStart: 6, sourceEnd: 10 },
    ]);

    expect(map.totalDuration).toBeCloseTo(7);
    expect(map.outputToSource(0)?.sourceTime).toBeCloseTo(1);
    expect(map.outputToSource(2)?.sourceTime).toBeCloseTo(3);
    expect(map.outputToSource(3)?.clipId).toBe('c2');
    expect(map.outputToSource(3)?.sourceTime).toBeCloseTo(6);
    expect(map.outputToSource(5.5)?.sourceTime).toBeCloseTo(8.5);
    expect(map.outputToSource(7)?.sourceTime).toBeCloseTo(10);

    expect(map.sourceToOutput('c1', 2.5)).toBeCloseTo(1.5);
    expect(map.sourceToOutput('c2', 7)).toBeCloseTo(4);
    expect(map.sourceToOutput('c1', 5)).toBeNull();
    expect(map.sourceToOutput('missing', 1)).toBeNull();
  });
});

describe('splitClipAt', () => {
  test('rejects splits closer than 0.60s to left or right edge', () => {
    const project = makeProject({
      clips: [{ id: 'c1', label: 'A', sourceStart: 0, sourceEnd: 5 }],
    });

    const tooLeft = splitClipAt(project, 'c1', 0.59);
    expect(tooLeft.ok).toBe(false);
    if (!tooLeft.ok) expect(tooLeft.reason).toBe('too_short');

    const tooRight = splitClipAt(project, 'c1', 4.41);
    expect(tooRight.ok).toBe(false);
    if (!tooRight.ok) expect(tooRight.reason).toBe('too_short');
  });

  test('splits clip at exact 0.60s boundary and computes sourceMid', () => {
    const project = makeProject({
      clips: [{ id: 'c1', label: 'A', sourceStart: 2, sourceEnd: 7 }],
    });

    const res = splitClipAt(project, 'c1', 0.6, 'c2');
    expect(res.ok).toBe(true);
    if (res.ok) {
      expect(res.sourceMid).toBeCloseTo(2.6);
      expect(res.project.clips).toHaveLength(2);
      expect(res.project.clips[0]).toMatchObject({ id: 'c1', sourceStart: 2, sourceEnd: 2.6 });
      expect(res.project.clips[1]).toMatchObject({ id: 'c2', sourceStart: 2.6, sourceEnd: 7 });
    }
  });
});

describe('rippleDeleteClip', () => {
  test('rejects deleting the last remaining clip', () => {
    const project = makeProject();
    const res = rippleDeleteClip(project, 'c1');
    expect(res.ok).toBe(false);
    if (!res.ok) expect(res.reason).toBe('last_clip');
  });

  test('applies 0.60s uniform retention rule to overlapping zoom clips', () => {
    const baseZoom = {
      enterDuration: 0.7,
      exitDuration: 0.7,
      scale: 1.6,
      mode: 'fixed' as const,
      focus: { x: 0.5, y: 0.5 },
      origin: 'automatic' as const,
      easing: 'spring' as const,
    };
    const project = makeProject({
      clips: [
        { id: 'c1', label: 'A', sourceStart: 0, sourceEnd: 1.5 },
        { id: 'c2', label: 'B', sourceStart: 1.5, sourceEnd: 3.0 }, // delete [1.5, 3.0], delta = 1.5
        { id: 'c3', label: 'C', sourceStart: 3.0, sourceEnd: 8.0 },
      ],
      zooms: [
        { ...baseZoom, id: 'z-drop-inside', startTime: 1.6, endTime: 2.8 },
        { ...baseZoom, id: 'z-drop-short', startTime: 1.0, endTime: 2.0 }, // remaining 0.5 < 0.60 -> drop
        { ...baseZoom, id: 'z-drop-short-2', startTime: 1.0, endTime: 2.5 }, // remaining 0.5 < 0.60 -> drop
        { ...baseZoom, id: 'z-keep-exact', startTime: 0.9, endTime: 2.0 }, // remaining 0.60 -> keep [0.9, 1.5]
        { ...baseZoom, id: 'z-keep-span', startTime: 1.0, endTime: 3.5 }, // overlap 1.5, remaining 1.0 -> keep [1.0, 2.0]
        { ...baseZoom, id: 'z-shift-after', startTime: 4.0, endTime: 5.5 }, // shift -> [2.5, 4.0]
      ],
    });

    const res = rippleDeleteClip(project, 'c2');
    expect(res.ok).toBe(true);
    if (res.ok) {
      expect(res.project.zooms.map((z) => [z.id, z.startTime, z.endTime])).toEqual([
        ['z-keep-exact', 0.9, 1.5],
        ['z-keep-span', 1.0, 2.0],
        ['z-shift-after', 2.5, 4.0],
      ]);
    }
  });
});

describe('addManualZoomClip', () => {
  test('clamps to next zoom clip and rejects insufficient space', () => {
    const project = makeProject({
      zooms: [
        {
          id: 'z1',
          startTime: 2.0,
          endTime: 4.0,
          enterDuration: 0.7,
          exitDuration: 0.7,
          scale: 1.6,
          mode: 'auto',
          focus: { x: 0.5, y: 0.5 },
          origin: 'manual',
          easing: 'spring',
        },
      ],
    });

    const okRes = addManualZoomClip(project, 0.5, 'z2');
    expect(okRes.ok).toBe(true);
    if (okRes.ok) {
      expect(okRes.zoom.startTime).toBeCloseTo(0.5);
      expect(okRes.zoom.endTime).toBeCloseTo(2.0);
      expect(okRes.zoom.motionType).toBe('2d');
    }

    const ok3DRes = addManualZoomClip(project, 4.5, 'z3', '3d');
    expect(ok3DRes.ok).toBe(true);
    if (ok3DRes.ok) {
      expect(ok3DRes.zoom).toMatchObject({
        id: 'z3',
        motionType: '3d',
        intensity: 'default',
        tiltPreset: 'auto',
        rotateX: 0,
        rotateY: 0,
        rotateZ: 0,
        offsetX: 0,
        offsetY: 0,
      });
    }

    const tightRes = addManualZoomClip(project, 1.6);
    expect(tightRes.ok).toBe(false);
    if (!tightRes.ok) expect(tightRes.reason).toBe('insufficient_space');
  });
});

describe('FocuSee 2D/3D speed presets and batch motion conversion', () => {
  test('clamps 4 speed presets to 45% of clip duration', () => {
    expect(ZOOM_SPEED_PRESETS.map((p) => [p.id, p.durationSec])).toEqual([
      ['slow', 1.1],
      ['medium', 0.7],
      ['fast', 0.45],
      ['veryFast', 0.25],
    ]);

    // 1.20s clip -> max 45% = 0.54s
    expect(computeClampedTransitionDuration({ startTime: 1.0, endTime: 2.2 }, 1.1)).toBeCloseTo(0.54, 6);
    expect(computeClampedTransitionDuration({ startTime: 1.0, endTime: 2.2 }, 0.7)).toBeCloseTo(0.54, 6);
    expect(computeClampedTransitionDuration({ startTime: 1.0, endTime: 2.2 }, 0.45)).toBeCloseTo(0.45, 6);
    // 4.00s clip -> max 45% = 1.80s (unclamped for all 4 presets)
    expect(computeClampedTransitionDuration({ startTime: 1.0, endTime: 5.0 }, 1.1)).toBeCloseTo(1.1, 6);
  });

  test('switches single clip and batch converts all clips between 2d and 3d while filling defaults', () => {
    const legacyZoom = {
      id: 'z1',
      startTime: 1.0,
      endTime: 5.0,
      enterDuration: 0.7,
      exitDuration: 0.7,
      scale: 1.6,
      mode: 'auto' as const,
      focus: { x: 0.3, y: 0.4 },
      origin: 'automatic' as const,
      easing: 'spring' as const,
    };

    const patchTo3D = buildZoomMotionSwitchPatch(legacyZoom, '3d');
    expect(patchTo3D).toEqual({
      motionType: '3d',
      intensity: 'default',
      tiltPreset: 'auto',
      rotateX: 0,
      rotateY: 0,
      rotateZ: 0,
      offsetX: 0,
      offsetY: 0,
    });

    const project = makeProject({
      zooms: [
        legacyZoom,
        {
          ...legacyZoom,
          id: 'z2',
          startTime: 6.0,
          endTime: 9.0,
          motionType: '3d',
          intensity: 'strong',
          tiltPreset: 'right',
        },
      ],
    });

    const all3D = convertAllZoomsMotionType(project, '3d');
    expect(all3D.zooms[0]).toMatchObject({ id: 'z1', motionType: '3d', intensity: 'default', tiltPreset: 'auto' });
    expect(all3D.zooms[1]).toMatchObject({ id: 'z2', motionType: '3d', intensity: 'strong', tiltPreset: 'right' });

    // Already all 3D with complete fields -> idempotent reference
    expect(convertAllZoomsMotionType(all3D, '3d')).toBe(all3D);

    const all2D = convertAllZoomsMotionType(all3D, '2d');
    expect(all2D.zooms.every((z) => z.motionType === '2d')).toBe(true);
    expect(convertAllZoomsMotionType(all2D, '2d')).toBe(all2D);
  });
});

describe('snapTimelineTime and computeZoomAnchorScrollLeft', () => {
  test('snaps within 8px and bypasses when Alt is held', () => {
    expect(snapTimelineTime(2.07, [0, 2, 5], 100, true, false)).toBe(2);
    expect(snapTimelineTime(2.09, [0, 2, 5], 100, true, false)).toBe(2.09);
    expect(snapTimelineTime(2.05, [0, 2, 5], 100, true, true)).toBe(2.05);
    expect(snapTimelineTime(2.05, [0, 2, 5], 100, false, false)).toBe(2.05);
  });

  test('preserves anchor time when zooming timeline', () => {
    // scrollLeft=100, anchorOffsetX=200, oldPxPerSec=50 => anchorTime=6s
    // newPxPerSec=100 => nextScrollLeft = 6*100 - 200 = 400
    expect(computeZoomAnchorScrollLeft(100, 200, 50, 100)).toBe(400);
    expect(computeZoomAnchorScrollLeft(0, 50, 100, 50)).toBe(0);
  });
});

describe('resizeZoomClip', () => {
  const baseZoom = {
    enterDuration: 0.7,
    exitDuration: 0.7,
    scale: 1.6,
    mode: 'auto' as const,
    focus: { x: 0.5, y: 0.5 },
    origin: 'manual' as const,
    easing: 'spring' as const,
  };

  test('enforces 0.60s minimum duration and prevents overlap with adjacent zoom clips', () => {
    const project = makeProject({
      zooms: [
        { ...baseZoom, id: 'z1', startTime: 0.5, endTime: 2.0 },
        { ...baseZoom, id: 'z2', startTime: 3.0, endTime: 5.0 },
        { ...baseZoom, id: 'z3', startTime: 6.5, endTime: 8.0 },
      ],
    });

    // Drag start left into z1 -> clamped to z1.endTime (2.0)
    const leftClamped = resizeZoomClip(project, 'z2', 'start', 1.2);
    expect(leftClamped?.zooms[1]).toMatchObject({ startTime: 2.0, endTime: 5.0 });

    // Drag start right past 5.0 - 0.60 -> clamped to 4.40
    const minStart = resizeZoomClip(project, 'z2', 'start', 4.9);
    expect(minStart?.zooms[1]).toMatchObject({ startTime: 4.4, endTime: 5.0 });

    // Drag end right into z3 -> clamped to z3.startTime (6.5)
    const rightClamped = resizeZoomClip(project, 'z2', 'end', 7.5);
    expect(rightClamped?.zooms[1]).toMatchObject({ startTime: 3.0, endTime: 6.5 });

    // Drag end left past 3.0 + 0.60 -> clamped to 3.60
    const minEnd = resizeZoomClip(project, 'z2', 'end', 3.1);
    expect(minEnd?.zooms[1]).toMatchObject({ startTime: 3.0, endTime: 3.6 });

    // Unchanged or missing returns null
    expect(resizeZoomClip(project, 'z2', 'start', 3.0)).toBeNull();
    expect(resizeZoomClip(project, 'missing', 'end', 4.0)).toBeNull();
  });

  test('explicit transaction coalesces 50 consecutive timeline updates into 1 history entry', () => {
    const initialProject = makeProject({
      zooms: [{ ...baseZoom, id: 'z1', startTime: 1.0, endTime: 3.0 }],
    });
    const history = new HistoryStack<ProjectSchema>();

    history.beginTransaction(initialProject);
    expect(history.hasPendingTransaction).toBe(true);
    expect(history.pastLength).toBe(0);

    let current = initialProject;
    for (let i = 1; i <= 50; i += 1) {
      const nextEnd = Number((3.0 + i * 0.05).toFixed(4));
      const updated = resizeZoomClip(current, 'z1', 'end', nextEnd);
      expect(updated).not.toBeNull();
      current = updated!;
    }

    expect(current.zooms[0].endTime).toBeCloseTo(5.5, 6);
    expect(history.pastLength).toBe(0);

    const committed = history.commitTransaction(current);
    expect(committed).toBe(true);
    expect(history.hasPendingTransaction).toBe(false);
    expect(history.pastLength).toBe(1);

    // Single undo restores the exact baseline before the 50 continuous updates.
    const restored = history.undo(current);
    expect(restored).toEqual(initialProject);
    expect(history.pastLength).toBe(0);
    expect(history.futureLength).toBe(1);
  });
});

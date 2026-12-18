// @ts-expect-error -- @types/bun is not installed in package.json.
import { describe, expect, test } from 'bun:test';
import {
  applyScenePreset,
  computeAutoTimelineHeight,
  computeTimelineTrackHeights,
  findAdjacentMarker,
  isEditableTarget,
  resolveEditorShortcut,
  SCENE_PRESETS,
  SHORTCUT_GROUPS,
} from './editorWorkbench';
import type { ProjectSchema } from './types';

function makeProject(): ProjectSchema {
  return {
    schemaVersion: 1,
    projectId: 'p1',
    title: 'Demo',
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
    sourceMedia: {
      videoFile: 'raw.mp4',
      systemAudioFile: null,
      micAudioFile: null,
      pointerFile: 'pointer.json',
      waveformFile: null,
      width: 1920,
      height: 1080,
      fps: 60,
      durationSec: 12,
      hasSystemAudio: false,
      hasMicAudio: false,
    },
    clips: [{ id: 'c1', label: 'Clip 1', sourceStart: 0, sourceEnd: 12 }],
    markers: [],
    zooms: [],
    appearance: {
      backgroundId: 'ocean',
      aspectRatio: '16:9',
      padding: 40,
      cornerRadius: 10,
      shadowIntensity: 52,
      frameStyle: 'none',
      tilt3D: false,
    },
    cursor: {
      style: 'system',
      scale: 1.35,
      smoothness: 0.7,
      clickRipple: true,
      autoHideIdle: false,
    },
    audioMix: {
      systemVolume: 90,
      micVolume: 100,
      duckingEnabled: true,
    },
    exportPreset: {
      format: 'mp4_h264',
      resolution: '1080p',
      fps: 60,
    },
  };
}

const baseCtx = {
  isEditable: false,
  isExportOpen: false,
  isShortcutsOpen: false,
  isPresetOpen: false,
};

function keyEvent(
  partial: Partial<{
    key: string;
    code: string;
    ctrlKey: boolean;
    metaKey: boolean;
    shiftKey: boolean;
    altKey: boolean;
  }>,
) {
  return {
    key: '',
    code: '',
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
    altKey: false,
    ...partial,
  };
}

describe('SCENE_PRESETS and applyScenePreset', () => {
  test('contains 4 presets and applies appearance while preserving shadowIntensity', () => {
    expect(SCENE_PRESETS).toHaveLength(4);
    const project = makeProject();

    const vertical = applyScenePreset(project, 'violet-vertical');
    expect(vertical.appearance).toEqual({
      backgroundId: 'violet',
      aspectRatio: '9:16',
      padding: 28,
      cornerRadius: 14,
      shadowIntensity: 52,
      frameStyle: 'none',
      tilt3D: false,
    });
    expect(project.appearance.backgroundId).toBe('ocean');

    const sunset = applyScenePreset(project, 'sunset-3d');
    expect(sunset.appearance.tilt3D).toBe(true);
    expect(sunset.appearance.frameStyle).toBe('win11');
  });
});

describe('isEditableTarget and resolveEditorShortcut', () => {
  test('detects text input, textarea, select, and contentEditable targets while ignoring range inputs', () => {
    expect(isEditableTarget({ tagName: 'INPUT' })).toBe(true);
    expect(isEditableTarget({ tagName: 'INPUT', type: 'text' })).toBe(true);
    expect(isEditableTarget({ tagName: 'INPUT', type: 'range' })).toBe(false);
    expect(isEditableTarget({ tagName: 'INPUT', type: 'checkbox' })).toBe(false);
    expect(isEditableTarget({ tagName: 'INPUT', type: 'button' })).toBe(false);
    expect(isEditableTarget({ tagName: 'textarea' })).toBe(true);
    expect(isEditableTarget({ tagName: 'SELECT' })).toBe(true);
    expect(isEditableTarget({ tagName: 'DIV', isContentEditable: true })).toBe(true);
    expect(isEditableTarget({ tagName: 'BUTTON', isContentEditable: false })).toBe(false);
    expect(isEditableTarget(null)).toBe(false);
  });

  test('maps Windows shortcuts and blocks them when editable or modal is open', () => {
    expect(resolveEditorShortcut(keyEvent({ key: ' ', code: 'Space' }), baseCtx)).toBe('togglePlay');
    expect(resolveEditorShortcut(keyEvent({ key: 'b', code: 'KeyB' }), baseCtx)).toBe('toggleRazor');
    expect(resolveEditorShortcut(keyEvent({ key: 'm', code: 'KeyM' }), baseCtx)).toBe('addMarker');
    expect(resolveEditorShortcut(keyEvent({ key: 'Delete', code: 'Delete' }), baseCtx)).toBe('deleteSelected');
    expect(resolveEditorShortcut(keyEvent({ key: 'z', ctrlKey: true }), baseCtx)).toBe('undo');
    expect(resolveEditorShortcut(keyEvent({ key: 'y', ctrlKey: true }), baseCtx)).toBe('redo');
    expect(resolveEditorShortcut(keyEvent({ key: 'Z', ctrlKey: true, shiftKey: true }), baseCtx)).toBe('redo');
    expect(resolveEditorShortcut(keyEvent({ key: 'e', ctrlKey: true }), baseCtx)).toBe('export');
    expect(resolveEditorShortcut(keyEvent({ key: '/', ctrlKey: true, code: 'Slash' }), baseCtx)).toBe('toggleShortcuts');
    expect(resolveEditorShortcut(keyEvent({ key: 'Escape' }), baseCtx)).toBe('escape');

    // Editable target blocks shortcuts
    expect(resolveEditorShortcut(keyEvent({ key: ' ', code: 'Space' }), { ...baseCtx, isEditable: true })).toBeNull();
    expect(resolveEditorShortcut(keyEvent({ key: 'Delete' }), { ...baseCtx, isEditable: true })).toBeNull();
    expect(resolveEditorShortcut(keyEvent({ key: 'z', ctrlKey: true }), { ...baseCtx, isEditable: true })).toBeNull();

    // Shortcuts modal blocks single keys but allows Esc and Ctrl+/
    expect(resolveEditorShortcut(keyEvent({ key: ' ', code: 'Space' }), { ...baseCtx, isShortcutsOpen: true })).toBeNull();
    expect(resolveEditorShortcut(keyEvent({ key: 'Escape' }), { ...baseCtx, isShortcutsOpen: true })).toBe('escape');
    expect(resolveEditorShortcut(keyEvent({ key: '/', ctrlKey: true }), { ...baseCtx, isShortcutsOpen: true })).toBe('toggleShortcuts');

    // Export modal blocks all editor shortcuts
    expect(resolveEditorShortcut(keyEvent({ key: 'e', ctrlKey: true }), { ...baseCtx, isExportOpen: true })).toBeNull();
    expect(resolveEditorShortcut(keyEvent({ key: '/', ctrlKey: true }), { ...baseCtx, isExportOpen: true })).toBeNull();
  });

  test('lists exactly 14 Windows shortcuts without macOS symbols', () => {
    const all = SHORTCUT_GROUPS.flatMap((g) => g.items);
    expect(all).toHaveLength(14);
    const serialized = JSON.stringify(SHORTCUT_GROUPS);
    expect(serialized).not.toMatch(/[⌘⌥⌃]/);
  });
});

describe('findAdjacentMarker and timeline height metrics', () => {
  test('finds previous and next marker relative to playhead', () => {
    const markers = [
      { id: 'm2', time: 5.0, label: 'Two' },
      { id: 'm1', time: 1.5, label: 'One' },
      { id: 'm3', time: 9.0, label: 'Three' },
    ];
    expect(findAdjacentMarker(markers, 5.0, 'prev')?.id).toBe('m1');
    expect(findAdjacentMarker(markers, 5.0, 'next')?.id).toBe('m3');
    expect(findAdjacentMarker(markers, 1.5, 'prev')).toBeNull();
    expect(findAdjacentMarker(markers, 9.0, 'next')).toBeNull();
  });

  test('scales 3 tracks cleanly inside minimum window budget', () => {
    expect(computeAutoTimelineHeight(524)).toBe(228);
    expect(computeAutoTimelineHeight(380)).toBe(170);
    const heights = computeTimelineTrackHeights(170, true, true);
    expect(heights.trackScale).toBeGreaterThanOrEqual(0.5);
    expect(heights.markerHeight + heights.videoHeight + heights.zoomHeight).toBeCloseTo(87, 1);
  });
});

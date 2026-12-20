// @ts-expect-error -- @types/bun is not installed in package.json.
import { describe, expect, test } from 'bun:test';
import {
  applyScenePreset,
  computeAutoTimelineHeight,
  computeEditorHorizontalLayout,
  computeTimelineTrackHeights,
  EDITOR_MIN_STAGE_WIDTH,
  findAdjacentMarker,
  isEditableTarget,
  resolveEditorShortcut,
  SCENE_PRESETS,
  SHORTCUT_GROUPS,
  TIMELINE_NATURAL_TOTAL_H,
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
      showBackground: true,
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

  test('enforces horizontal breakpoints and minimum stage net width across 840x600, 1080p@150%, and 1080p@125%', () => {
    // 840x600 minimum window (breakpoint B: < 1120px)
    const minWindow = computeEditorHorizontalLayout(840, {
      sidebarOpen: true,
      inspectorWidth: 360,
    });
    expect(minWindow.compactTimelineControls).toBe(true);
    expect(minWindow.defaultSidebarOpen).toBe(false);
    expect(minWindow.isNarrowWindow).toBe(true);
    expect(minWindow.iconOnlyTimelineControls).toBe(true);
    expect(minWindow.sidebarOverlay).toBe(true);
    expect(minWindow.inspectorResizable).toBe(false);
    expect(minWindow.effectiveInspectorWidth).toBe(286);
    expect(minWindow.stageNetWidth).toBe(553);
    expect(minWindow.stageNetWidth).toBeGreaterThanOrEqual(EDITOR_MIN_STAGE_WIDTH);
    expect(minWindow.compactMonitorControls).toBe(true);
    expect(minWindow.titleMaxWidth).toBe(140);
    expect(minWindow.timelineZoomSliderWidth).toBe(64);
    expect(minWindow.stagePadding).toBe(16);
    expect(minWindow.trackHeaderWidth).toBe(52);

    // 1080p @ 150% DPI maximized (1280px logical width: breakpoint A < 1320px, <= 1280px auto-collapse)
    const dpi150 = computeEditorHorizontalLayout(1280);
    expect(dpi150.compactTimelineControls).toBe(true);
    expect(dpi150.defaultSidebarOpen).toBe(false);
    expect(dpi150.isNarrowWindow).toBe(false);
    expect(dpi150.iconOnlyTimelineControls).toBe(false);
    expect(dpi150.sidebarOverlay).toBe(false);
    expect(dpi150.inspectorResizable).toBe(true);
    expect(dpi150.timelineZoomSliderWidth).toBe(64);
    expect(dpi150.stagePadding).toBe(16);
    expect(dpi150.titleMaxWidth).toBe(240);
    expect(dpi150.trackHeaderWidth).toBe(112);
    expect(dpi150.stageNetWidth).toBe(993);
    expect(dpi150.compactMonitorControls).toBe(false);

    // 1080p @ 125% DPI maximized (1536px logical width: full layout)
    const dpi125 = computeEditorHorizontalLayout(1536);
    expect(dpi125.compactTimelineControls).toBe(false);
    expect(dpi125.defaultSidebarOpen).toBe(true);
    expect(dpi125.isNarrowWindow).toBe(false);
    expect(dpi125.iconOnlyTimelineControls).toBe(false);
    expect(dpi125.timelineZoomSliderWidth).toBe(96);
    expect(dpi125.stagePadding).toBe(28);
    expect(dpi125.trackHeaderWidth).toBe(112);
    expect(dpi125.stageNetWidth).toBe(1025);
    expect(dpi125.compactMonitorControls).toBe(false);

    // Exact breakpoint boundaries & stage net width clamp when sidebar is open at 1120px
    const at1120 = computeEditorHorizontalLayout(1120, {
      sidebarOpen: true,
      inspectorWidth: 380,
    });
    expect(at1120.isNarrowWindow).toBe(false);
    expect(at1120.sidebarOverlay).toBe(false);
    expect(at1120.stageNetWidth).toBeGreaterThanOrEqual(EDITOR_MIN_STAGE_WIDTH);
    expect(at1120.effectiveInspectorWidth).toBe(375);

    expect(computeEditorHorizontalLayout(1119).isNarrowWindow).toBe(true);
    expect(computeEditorHorizontalLayout(1281).defaultSidebarOpen).toBe(true);
    expect(computeEditorHorizontalLayout(1319).compactTimelineControls).toBe(true);
    expect(computeEditorHorizontalLayout(1320).compactTimelineControls).toBe(false);
  });

  test('scales 3 tracks cleanly inside minimum window, 1080p@150%, and 1080p@125% vertical budgets', () => {
    // 1080p @ 125% DPI: client 784px - 44px topbar = 740px available
    expect(computeAutoTimelineHeight(740)).toBe(228);
    // 1080p @ 150% DPI: client 640px - 44px topbar = 596px available
    expect(computeAutoTimelineHeight(596)).toBe(228);
    // Tight 150% DPI / non-maximized window: available 474px -> compactBudget = 196px
    expect(computeAutoTimelineHeight(474)).toBe(196);
    // 840x600 minimum window client 568px - 44px = 524px, and floor at 170px
    expect(computeAutoTimelineHeight(524)).toBe(228);
    expect(computeAutoTimelineHeight(448)).toBe(170);
    expect(computeAutoTimelineHeight(380)).toBe(170);

    // Extreme minimum panelHeight=170 with 16px compact overview bar visible
    const minWithOverview = computeTimelineTrackHeights(170, true, true);
    expect(minWithOverview.controlsHeight).toBe(40);
    expect(minWithOverview.rulerHeight).toBe(26);
    expect(minWithOverview.overviewHeight).toBe(16);
    expect(minWithOverview.viewportHeight).toBe(87);
    expect(minWithOverview.trackScale).toBeCloseTo(87 / TIMELINE_NATURAL_TOTAL_H, 5);
    expect(minWithOverview.markerHeight).toBeCloseTo((26 * 87) / 122, 4);
    expect(minWithOverview.videoHeight).toBeCloseTo((64 * 87) / 122, 4);
    expect(minWithOverview.zoomHeight).toBeCloseTo((32 * 87) / 122, 4);
    expect(
      minWithOverview.markerHeight + minWithOverview.videoHeight + minWithOverview.zoomHeight,
    ).toBeCloseTo(87, 4);

    // Without overview bar, viewportHeight reclaims 16px
    const minNoOverview = computeTimelineTrackHeights(170, false, true);
    expect(minNoOverview.overviewHeight).toBe(0);
    expect(minNoOverview.viewportHeight).toBe(103);
    expect(minNoOverview.trackScale).toBeCloseTo(103 / TIMELINE_NATURAL_TOTAL_H, 5);

    // Track scale clamp boundaries [0.5, 2.0]
    expect(computeTimelineTrackHeights(100, true, true).trackScale).toBe(0.5);
    expect(computeTimelineTrackHeights(500, false, false).trackScale).toBe(2.0);
  });
});

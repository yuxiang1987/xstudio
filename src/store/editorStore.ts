// Minimal external store using React 19 useSyncExternalStore (zero extra dependencies).
// High-frequency playback time stays outside this store (driven via refs in EditorMainWindow).

import { useSyncExternalStore } from 'react';
import type { InspectorRoute } from '../core/editorWorkbench';
import { DEFAULT_HISTORY_LIMIT, HistoryStack } from '../core/historyStack';
import { getStoredTheme } from '../core/themeSync';
import {
  addManualZoomClip,
  removeZoomClip,
  rippleDeleteClip,
  splitClipAt,
} from '../core/timelineOps';
import type { Marker, PointerTrackFile, ProjectAssetUrls, ProjectSchema } from '../core/types';

export type TimelineTool = 'select' | 'razor';
export type ThemeMode = 'light' | 'dark';
export type PreviewQuality = 'smooth' | 'original';

export type SelectionTarget =
  | { kind: 'clip'; id: string }
  | { kind: 'zoom'; id: string }
  | { kind: 'marker'; id: string }
  | null;

export interface ToastMessage {
  id: number;
  text: string;
}

export interface EditorState {
  projectFilePath: string | null;
  project: ProjectSchema | null;
  assetUrls: ProjectAssetUrls | null;
  pointerTrack: PointerTrackFile | null;
  tool: TimelineTool;
  selection: SelectionTarget;
  inspectorRoute: InspectorRoute;
  pxPerSec: number;
  snapEnabled: boolean;
  isPlaying: boolean;
  isExportOpen: boolean;
  theme: ThemeMode;
  previewQuality: PreviewQuality;
  canUndo: boolean;
  canRedo: boolean;
  toast: ToastMessage | null;
}

export const MIN_PX_PER_SEC = 32;
export const MAX_PX_PER_SEC = 110;
export const DEFAULT_PX_PER_SEC = 56;

const history = new HistoryStack<ProjectSchema>(DEFAULT_HISTORY_LIMIT);
const listeners = new Set<() => void>();
let toastSeq = 0;
let toastTimer: ReturnType<typeof setTimeout> | null = null;

let state: EditorState = {
  projectFilePath: null,
  project: null,
  assetUrls: null,
  pointerTrack: null,
  tool: 'select',
  selection: null,
  inspectorRoute: { kind: 'overview' },
  pxPerSec: DEFAULT_PX_PER_SEC,
  snapEnabled: true,
  isPlaying: false,
  isExportOpen: false,
  theme: getStoredTheme(),
  previewQuality: 'original',
  canUndo: false,
  canRedo: false,
  toast: null,
};

function emit(): void {
  for (const listener of listeners) {
    listener();
  }
}

function setState(partial: Partial<EditorState>): void {
  state = { ...state, ...partial };
  emit();
}

function syncHistoryFlags(): Pick<EditorState, 'canUndo' | 'canRedo'> {
  return {
    canUndo: history.canUndo,
    canRedo: history.canRedo,
  };
}

export function subscribeEditorStore(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function getEditorState(): EditorState {
  return state;
}

export function useEditorStore<T>(selector: (s: EditorState) => T): T {
  return useSyncExternalStore(
    subscribeEditorStore,
    () => selector(state),
    () => selector(state),
  );
}

export function showToast(text: string, durationMs = 2600): void {
  toastSeq += 1;
  const id = toastSeq;
  if (toastTimer !== null) {
    clearTimeout(toastTimer);
  }
  setState({ toast: { id, text } });
  toastTimer = setTimeout(() => {
    if (state.toast?.id === id) {
      setState({ toast: null });
    }
    toastTimer = null;
  }, durationMs);
}

export function setLoadedProject(
  projectFilePath: string,
  project: ProjectSchema,
  assetUrls: ProjectAssetUrls,
  pointerTrack: PointerTrackFile | null,
): void {
  history.clear();
  const firstClipId = project.clips[0]?.id ?? null;
  setState({
    projectFilePath,
    project,
    assetUrls,
    pointerTrack,
    selection: firstClipId ? { kind: 'clip', id: firstClipId } : null,
    inspectorRoute: { kind: 'overview' },
    tool: 'select',
    isPlaying: false,
    ...syncHistoryFlags(),
  });
}

export function clearLoadedProject(): void {
  history.clear();
  setState({
    projectFilePath: null,
    project: null,
    assetUrls: null,
    pointerTrack: null,
    selection: null,
    inspectorRoute: { kind: 'overview' },
    tool: 'select',
    isPlaying: false,
    isExportOpen: false,
    ...syncHistoryFlags(),
  });
}

export function setTool(tool: TimelineTool): void {
  setState({ tool });
}

export function setSelection(selection: SelectionTarget): void {
  let nextRoute = state.inspectorRoute;
  if (selection?.kind === 'zoom') {
    nextRoute = { kind: 'zoomClip', clipId: selection.id };
  } else if (state.inspectorRoute.kind === 'zoomClip') {
    nextRoute = { kind: 'overview' };
  }
  setState({ selection, inspectorRoute: nextRoute });
}

export function setInspectorRoute(inspectorRoute: InspectorRoute): void {
  setState({ inspectorRoute });
}

export function setPxPerSec(pxPerSec: number): void {
  const clamped = Math.min(MAX_PX_PER_SEC, Math.max(MIN_PX_PER_SEC, pxPerSec));
  if (clamped !== state.pxPerSec) {
    setState({ pxPerSec: clamped });
  }
}

export function toggleSnap(): void {
  setState({ snapEnabled: !state.snapEnabled });
}

export function setIsPlaying(isPlaying: boolean): void {
  if (isPlaying !== state.isPlaying) {
    setState({ isPlaying });
  }
}

export function setIsExportOpen(isExportOpen: boolean): void {
  setState({ isExportOpen });
}

export function setTheme(theme: ThemeMode): void {
  if (theme !== state.theme) {
    setState({ theme });
  }
}

export function toggleTheme(): void {
  setState({ theme: state.theme === 'light' ? 'dark' : 'light' });
}

export function setPreviewQuality(previewQuality: PreviewQuality): void {
  if (previewQuality !== state.previewQuality) {
    setState({ previewQuality });
  }
}

export function beginProjectTransaction(): void {
  if (!state.project) {
    return;
  }
  history.beginTransaction(state.project);
}

export function updateProjectLive(updater: (prev: ProjectSchema) => ProjectSchema): void {
  if (!state.project) {
    return;
  }
  const next = updater(state.project);
  if (next !== state.project) {
    setState({ project: next });
  }
}

export function commitProjectTransaction(): boolean {
  if (!state.project) {
    history.cancelTransaction();
    return false;
  }
  const committed = history.commitTransaction(state.project);
  setState(syncHistoryFlags());
  return committed;
}

export function applyProjectStep(
  updater: (prev: ProjectSchema) => ProjectSchema,
): ProjectSchema | null {
  if (!state.project) {
    return null;
  }
  const next = updater(state.project);
  if (next === state.project) {
    return null;
  }
  history.pushStep(state.project);
  setState({
    project: next,
    ...syncHistoryFlags(),
  });
  return next;
}

export function splitClipAction(clipId: string, outputSplitTime: number): ProjectSchema | null {
  if (!state.project) {
    return null;
  }
  const result = splitClipAt(state.project, clipId, outputSplitTime);
  if (!result.ok) {
    showToast(result.message);
    return null;
  }
  history.pushStep(state.project);
  setState({
    project: result.project,
    tool: 'select',
    selection: { kind: 'clip', id: result.rightClipId },
    inspectorRoute: state.inspectorRoute.kind === 'zoomClip' ? { kind: 'overview' } : state.inspectorRoute,
    ...syncHistoryFlags(),
  });
  return result.project;
}

export function addMarkerAction(outputTime: number, label?: string): ProjectSchema | null {
  if (!state.project) {
    return null;
  }
  const time = Math.max(0, Math.round(outputTime * 1000) / 1000);
  const nextIndex = state.project.markers.length + 1;
  const marker: Marker = {
    id: `marker-${Date.now()}-${nextIndex}`,
    time,
    label: label?.trim() || `标记 #${nextIndex}`,
  };
  const nextMarkers = [...state.project.markers, marker].sort((a, b) => a.time - b.time);
  const next: ProjectSchema = {
    ...state.project,
    markers: nextMarkers,
  };
  history.pushStep(state.project);
  setState({
    project: next,
    selection: { kind: 'marker', id: marker.id },
    inspectorRoute: state.inspectorRoute.kind === 'zoomClip' ? { kind: 'overview' } : state.inspectorRoute,
    ...syncHistoryFlags(),
  });
  return next;
}

export function renameMarkerAction(markerId: string, label: string): ProjectSchema | null {
  if (!state.project) {
    return null;
  }
  const trimmed = label.trim();
  if (!trimmed) {
    return null;
  }
  const existing = state.project.markers.find((m) => m.id === markerId);
  if (!existing || existing.label === trimmed) {
    return null;
  }
  const next: ProjectSchema = {
    ...state.project,
    markers: state.project.markers.map((m) => (m.id === markerId ? { ...m, label: trimmed } : m)),
  };
  history.pushStep(state.project);
  setState({
    project: next,
    ...syncHistoryFlags(),
  });
  return next;
}

export function removeMarkerAction(markerId: string): ProjectSchema | null {
  if (!state.project) {
    return null;
  }
  const nextMarkers = state.project.markers.filter((m) => m.id !== markerId);
  if (nextMarkers.length === state.project.markers.length) {
    return null;
  }
  const next: ProjectSchema = {
    ...state.project,
    markers: nextMarkers,
  };
  history.pushStep(state.project);
  setState({
    project: next,
    selection:
      state.selection?.kind === 'marker' && state.selection.id === markerId
        ? null
        : state.selection,
    ...syncHistoryFlags(),
  });
  return next;
}

export function removeZoomByIdAction(zoomId: string): ProjectSchema | null {
  if (!state.project) {
    return null;
  }
  const next = removeZoomClip(state.project, zoomId);
  if (!next) {
    return null;
  }
  history.pushStep(state.project);
  setState({
    project: next,
    selection:
      state.selection?.kind === 'zoom' && state.selection.id === zoomId ? null : state.selection,
    inspectorRoute:
      state.inspectorRoute.kind === 'zoomClip' && state.inspectorRoute.clipId === zoomId
        ? { kind: 'overview' }
        : state.inspectorRoute,
    ...syncHistoryFlags(),
  });
  return next;
}

export function deleteSelectedAction(): ProjectSchema | null {
  const { project, selection } = state;
  if (!project || !selection) {
    return null;
  }

  if (selection.kind === 'marker') {
    return removeMarkerAction(selection.id);
  }

  if (selection.kind === 'zoom') {
    return removeZoomByIdAction(selection.id);
  }

  const result = rippleDeleteClip(project, selection.id);
  if (!result.ok) {
    showToast(result.message);
    return null;
  }
  history.pushStep(project);
  const nextSelection: SelectionTarget = result.nextSelectedClipId
    ? { kind: 'clip', id: result.nextSelectedClipId }
    : null;
  const currentRoute = state.inspectorRoute;
  setState({
    project: result.project,
    selection: nextSelection,
    inspectorRoute:
      currentRoute.kind === 'zoomClip' &&
      !result.project.zooms.some((z) => z.id === currentRoute.clipId)
        ? { kind: 'overview' }
        : currentRoute,
    ...syncHistoryFlags(),
  });
  return result.project;
}

export function addZoomAction(outputTime: number): ProjectSchema | null {
  if (!state.project) {
    return null;
  }
  const result = addManualZoomClip(state.project, outputTime);
  if (!result.ok) {
    if (result.reason === 'inside_existing' && result.existingZoomId) {
      setState({
        selection: { kind: 'zoom', id: result.existingZoomId },
        inspectorRoute: { kind: 'zoomClip', clipId: result.existingZoomId },
      });
    }
    showToast(result.message);
    return null;
  }
  history.pushStep(state.project);
  setState({
    project: result.project,
    selection: { kind: 'zoom', id: result.zoom.id },
    inspectorRoute: { kind: 'zoomClip', clipId: result.zoom.id },
    ...syncHistoryFlags(),
  });
  return result.project;
}

function sanitizeSelection(project: ProjectSchema, selection: SelectionTarget): SelectionTarget {
  if (!selection) return null;
  if (selection.kind === 'clip') {
    return project.clips.some((c) => c.id === selection.id) ? selection : null;
  }
  if (selection.kind === 'zoom') {
    return project.zooms.some((z) => z.id === selection.id) ? selection : null;
  }
  return project.markers.some((m) => m.id === selection.id) ? selection : null;
}

export function undoAction(): ProjectSchema | null {
  if (!state.project) {
    return null;
  }
  const prev = history.undo(state.project);
  if (!prev) {
    showToast('没有可撤销的操作', 1600);
    return null;
  }
  const currentRoute = state.inspectorRoute;
  const routeStillValid =
    currentRoute.kind !== 'zoomClip' ||
    prev.zooms.some((z) => z.id === currentRoute.clipId);
  setState({
    project: prev,
    selection: sanitizeSelection(prev, state.selection),
    inspectorRoute: routeStillValid ? currentRoute : { kind: 'overview' },
    ...syncHistoryFlags(),
  });
  return prev;
}

export function redoAction(): ProjectSchema | null {
  if (!state.project) {
    return null;
  }
  const next = history.redo(state.project);
  if (!next) {
    showToast('没有可重做的操作', 1600);
    return null;
  }
  const currentRoute = state.inspectorRoute;
  const routeStillValid =
    currentRoute.kind !== 'zoomClip' ||
    next.zooms.some((z) => z.id === currentRoute.clipId);
  setState({
    project: next,
    selection: sanitizeSelection(next, state.selection),
    inspectorRoute: routeStillValid ? currentRoute : { kind: 'overview' },
    ...syncHistoryFlags(),
  });
  return next;
}

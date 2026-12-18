// Minimal external store using React 19 useSyncExternalStore (zero extra dependencies).
// High-frequency playback time stays outside this store (driven via refs in EditorMainWindow).

import { useSyncExternalStore } from 'react';
import { DEFAULT_HISTORY_LIMIT, HistoryStack } from '../core/historyStack';
import {
  addManualZoomClip,
  removeZoomClip,
  rippleDeleteClip,
  splitClipAt,
} from '../core/timelineOps';
import type { PointerTrackFile, ProjectAssetUrls, ProjectSchema } from '../core/types';

export type TimelineTool = 'select' | 'razor';
export type SelectionTarget =
  | { kind: 'clip'; id: string }
  | { kind: 'zoom'; id: string }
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
  pxPerSec: number;
  snapEnabled: boolean;
  isPlaying: boolean;
  isExportOpen: boolean;
  canUndo: boolean;
  canRedo: boolean;
  toast: ToastMessage | null;
}

const MIN_PX_PER_SEC = 32;
const MAX_PX_PER_SEC = 110;
const DEFAULT_PX_PER_SEC = 56;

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
  pxPerSec: DEFAULT_PX_PER_SEC,
  snapEnabled: true,
  isPlaying: false,
  isExportOpen: false,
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
    tool: 'select',
    isPlaying: false,
    ...syncHistoryFlags(),
  });
}

export function setTool(tool: TimelineTool): void {
  setState({ tool });
}

export function setSelection(selection: SelectionTarget): void {
  setState({ selection });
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
  setState({ project: next });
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
    ...syncHistoryFlags(),
  });
  return result.project;
}

export function deleteSelectedAction(): ProjectSchema | null {
  const { project, selection } = state;
  if (!project || !selection) {
    return null;
  }

  if (selection.kind === 'zoom') {
    const next = removeZoomClip(project, selection.id);
    if (!next) {
      return null;
    }
    history.pushStep(project);
    setState({
      project: next,
      selection: null,
      ...syncHistoryFlags(),
    });
    return next;
  }

  const result = rippleDeleteClip(project, selection.id);
  if (!result.ok) {
    showToast(result.message);
    return null;
  }
  history.pushStep(project);
  setState({
    project: result.project,
    selection: result.nextSelectedClipId
      ? { kind: 'clip', id: result.nextSelectedClipId }
      : null,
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
      setState({ selection: { kind: 'zoom', id: result.existingZoomId } });
    }
    showToast(result.message);
    return null;
  }
  history.pushStep(state.project);
  setState({
    project: result.project,
    selection: { kind: 'zoom', id: result.zoom.id },
    ...syncHistoryFlags(),
  });
  return result.project;
}

export function undoAction(): ProjectSchema | null {
  if (!state.project) {
    return null;
  }
  const prev = history.undo(state.project);
  if (!prev) {
    return null;
  }
  setState({
    project: prev,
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
    return null;
  }
  setState({
    project: next,
    ...syncHistoryFlags(),
  });
  return next;
}

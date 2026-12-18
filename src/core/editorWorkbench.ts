// Pure editor workbench helpers: scene presets, inspector routing, shortcuts, and timeline geometry.
// Zero DOM, zero React, and zero @tauri-apps/* dependencies.

import type {
  AppearanceConfig,
  AspectRatioPreset,
  BackgroundPresetId,
  FrameStyle,
  Marker,
  ProjectSchema,
} from './types';

export type InspectorSection = 'background' | 'layout' | 'frame' | 'cursor' | 'audio' | 'zoom';

export type InspectorRoute =
  | { kind: 'overview' }
  | { kind: 'section'; section: InspectorSection }
  | { kind: 'zoomClip'; clipId: string };

export interface CanvasPillState {
  label: string;
  value: string;
  objectY?: number;
}

export type ScenePresetId =
  | 'cobalt-standard'
  | 'warmpaper-minimal'
  | 'sunset-3d'
  | 'violet-vertical';

export interface ScenePreset {
  id: ScenePresetId;
  name: string;
  description: string;
  appearance: Omit<AppearanceConfig, 'shadowIntensity'>;
}

export const SCENE_PRESETS: readonly ScenePreset[] = [
  {
    id: 'cobalt-standard',
    name: '深海渐变 · 标准演示',
    description: '16:9 · 留白 54 · Win11',
    appearance: {
      backgroundId: 'cobalt',
      aspectRatio: '16:9',
      padding: 54,
      cornerRadius: 16,
      tilt3D: false,
      frameStyle: 'win11',
    },
  },
  {
    id: 'warmpaper-minimal',
    name: '暖白文档 · 极简清爽',
    description: '16:9 · 留白 64 · 浏览器',
    appearance: {
      backgroundId: 'warmpaper',
      aspectRatio: '16:9',
      padding: 64,
      cornerRadius: 18,
      tilt3D: false,
      frameStyle: 'browser',
    },
  },
  {
    id: 'sunset-3d',
    name: '落日暖橙 · 3D 透视',
    description: '16:9 · 留白 58 · 3D',
    appearance: {
      backgroundId: 'sunset',
      aspectRatio: '16:9',
      padding: 58,
      cornerRadius: 18,
      tilt3D: true,
      frameStyle: 'win11',
    },
  },
  {
    id: 'violet-vertical',
    name: '短视频竖屏 · 自动聚焦',
    description: '9:16 · 留白 28 · 无外框',
    appearance: {
      backgroundId: 'violet',
      aspectRatio: '9:16',
      padding: 28,
      cornerRadius: 14,
      tilt3D: false,
      frameStyle: 'none',
    },
  },
] as const;

export function applyScenePreset(project: ProjectSchema, presetId: ScenePresetId): ProjectSchema {
  const preset = SCENE_PRESETS.find((item) => item.id === presetId);
  if (!preset) {
    return project;
  }
  return {
    ...project,
    appearance: {
      ...project.appearance,
      ...preset.appearance,
    },
  };
}

export const BACKGROUND_LABELS: Record<BackgroundPresetId, string> = {
  ocean: '深海流体',
  cobalt: '钴蓝渐变',
  sunset: '落日暖橙',
  forest: '松林青灰',
  warmpaper: '暖白纸感',
  slate: '石墨深灰',
  violet: '暮光紫蓝',
  mint: '清雾浅绿',
};

export const BACKGROUND_IDS: readonly BackgroundPresetId[] = [
  'ocean',
  'cobalt',
  'sunset',
  'forest',
  'warmpaper',
  'slate',
  'violet',
  'mint',
];

export const ASPECT_RATIO_OPTIONS: readonly AspectRatioPreset[] = ['16:9', '9:16', '1:1', '4:3'];

export const FRAME_STYLE_LABELS: Record<FrameStyle, string> = {
  none: '无外框',
  win11: 'Windows 11',
  browser: '极简浏览器',
};

export interface EditableTargetLike {
  tagName?: string;
  type?: string;
  isContentEditable?: boolean;
}

const NON_TEXT_INPUT_TYPES = new Set([
  'range',
  'checkbox',
  'radio',
  'button',
  'submit',
  'reset',
  'color',
  'file',
]);

export function isEditableTarget(target: EditableTargetLike | null | undefined): boolean {
  if (!target) {
    return false;
  }
  if (target.isContentEditable) {
    return true;
  }
  const tag = target.tagName?.toUpperCase();
  if (tag === 'INPUT') {
    const inputType = target.type?.toLowerCase() ?? 'text';
    return !NON_TEXT_INPUT_TYPES.has(inputType);
  }
  return tag === 'TEXTAREA' || tag === 'SELECT';
}

export interface ShortcutKeyInput {
  key: string;
  code: string;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
}

export interface ShortcutContext {
  isEditable: boolean;
  isExportOpen: boolean;
  isShortcutsOpen: boolean;
  isPresetOpen: boolean;
}

export type EditorShortcutAction =
  | 'undo'
  | 'redo'
  | 'export'
  | 'toggleShortcuts'
  | 'escape'
  | 'togglePlay'
  | 'toggleRazor'
  | 'addMarker'
  | 'deleteSelected'
  | null;

export function resolveEditorShortcut(
  input: ShortcutKeyInput,
  context: ShortcutContext,
): EditorShortcutAction {
  if (context.isExportOpen) {
    // ExportModal manages its own Esc cancellation; block editor shortcuts during export.
    return null;
  }

  if (context.isEditable) {
    return null;
  }

  const keyLower = input.key.toLowerCase();
  const hasModal = context.isShortcutsOpen || context.isPresetOpen;

  if (input.key === 'Escape') {
    return 'escape';
  }

  if (input.ctrlKey && !input.altKey && !input.metaKey) {
    if (keyLower === '/' || input.code === 'Slash') {
      return 'toggleShortcuts';
    }
    if (hasModal) {
      return null;
    }
    if (keyLower === 'z' && !input.shiftKey) {
      return 'undo';
    }
    if (keyLower === 'y' || (keyLower === 'z' && input.shiftKey)) {
      return 'redo';
    }
    if (keyLower === 'e') {
      return 'export';
    }
    return null;
  }

  if (hasModal || input.ctrlKey || input.metaKey || input.altKey) {
    return null;
  }

  if (input.code === 'Space' || input.key === ' ') {
    return 'togglePlay';
  }
  if (keyLower === 'b') {
    return 'toggleRazor';
  }
  if (keyLower === 'm') {
    return 'addMarker';
  }
  if (input.key === 'Delete') {
    return 'deleteSelected';
  }

  return null;
}

export interface ShortcutEntry {
  keys: readonly string[];
  label: string;
  scope: string;
}

export interface ShortcutGroup {
  title: string;
  items: readonly ShortcutEntry[];
}

export const SHORTCUT_GROUPS: readonly ShortcutGroup[] = [
  {
    title: '采集与全局控制',
    items: [
      { keys: ['Ctrl', 'Alt', 'R'], label: '全局开始 / 停止录制', scope: '系统全局' },
      { keys: ['Ctrl', 'Alt', 'M'], label: '录制中或编辑器内实时打点', scope: '全局 / 编辑器' },
      { keys: ['Esc'], label: '取消倒计时 / 关闭当前弹窗', scope: '录制 / 编辑器' },
    ],
  },
  {
    title: '播放与时间线剪辑',
    items: [
      { keys: ['Space'], label: '播放 / 暂停预览', scope: '编辑器' },
      { keys: ['B'], label: '切换选择 / 切割工具', scope: '编辑器' },
      { keys: ['M'], label: '在当前播放头添加标记', scope: '编辑器' },
      { keys: ['Delete'], label: '删除选中缩放块、标记或波纹删除片段', scope: '编辑器' },
      { keys: ['Alt'], label: '按住拖拽临时绕过边缘磁吸', scope: '时间线' },
    ],
  },
  {
    title: '工程通用与视图缩放',
    items: [
      { keys: ['Ctrl', 'Z'], label: '撤销上一步操作', scope: '编辑器' },
      { keys: ['Ctrl', 'Y'], label: '重做操作', scope: '编辑器' },
      { keys: ['Ctrl', 'Shift', 'Z'], label: '重做操作（等效别名）', scope: '编辑器' },
      { keys: ['Ctrl', 'E'], label: '打开导出成片配置弹窗', scope: '编辑器' },
      { keys: ['Ctrl', '/'], label: '打开 / 关闭快捷键速查弹窗', scope: '编辑器' },
      { keys: ['Ctrl', '滚轮'], label: '以指针为锚点缩放时间线', scope: '时间线' },
    ],
  },
] as const;

export function findAdjacentMarker(
  markers: readonly Marker[],
  currentTime: number,
  direction: 'prev' | 'next',
  epsilon = 0.05,
): Marker | null {
  if (markers.length === 0) {
    return null;
  }
  const sorted = [...markers].sort((a, b) => a.time - b.time);
  if (direction === 'prev') {
    for (let i = sorted.length - 1; i >= 0; i -= 1) {
      if (sorted[i].time < currentTime - epsilon) {
        return sorted[i];
      }
    }
    return null;
  }
  for (let i = 0; i < sorted.length; i += 1) {
    if (sorted[i].time > currentTime + epsilon) {
      return sorted[i];
    }
  }
  return null;
}

export const TIMELINE_NATURAL_MARKER_H = 26;
export const TIMELINE_NATURAL_VIDEO_H = 64;
export const TIMELINE_NATURAL_ZOOM_H = 32;
export const TIMELINE_NATURAL_TOTAL_H =
  TIMELINE_NATURAL_MARKER_H + TIMELINE_NATURAL_VIDEO_H + TIMELINE_NATURAL_ZOOM_H;

export function computeAutoTimelineHeight(availableHeight: number): number {
  const compactBudget = Math.max(
    Math.min(availableHeight - 260 - 18, availableHeight * 0.44),
    170,
  );
  return Math.round(Math.min(228, compactBudget));
}

export function computeTimelineTrackHeights(
  panelHeight: number,
  overviewVisible: boolean,
  compact: boolean,
): {
  controlsHeight: number;
  rulerHeight: number;
  overviewHeight: number;
  markerHeight: number;
  videoHeight: number;
  zoomHeight: number;
  trackScale: number;
} {
  const controlsHeight = 40;
  const rulerHeight = 26;
  const overviewHeight = overviewVisible ? (compact ? 16 : 20) : 0;
  const dividerHeight = 1;
  const viewportHeight = Math.max(
    TIMELINE_NATURAL_TOTAL_H * 0.5,
    panelHeight - controlsHeight - rulerHeight - overviewHeight - dividerHeight,
  );
  const trackScale = Math.min(2.0, Math.max(0.5, viewportHeight / TIMELINE_NATURAL_TOTAL_H));
  return {
    controlsHeight,
    rulerHeight,
    overviewHeight,
    markerHeight: TIMELINE_NATURAL_MARKER_H * trackScale,
    videoHeight: TIMELINE_NATURAL_VIDEO_H * trackScale,
    zoomHeight: TIMELINE_NATURAL_ZOOM_H * trackScale,
    trackScale,
  };
}

export function formatTimecode(sec: number): string {
  const safe = Math.max(0, sec);
  const mins = Math.floor(safe / 60);
  const secs = Math.floor(safe % 60);
  const hundredths = Math.floor((safe - Math.floor(safe)) * 100);
  return `${String(mins).padStart(2, '0')}:${String(secs).padStart(2, '0')}.${String(hundredths).padStart(2, '0')}`;
}

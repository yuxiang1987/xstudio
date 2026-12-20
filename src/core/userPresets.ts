import type { AppTheme } from './themeSync';
import type { AppearanceConfig, AudioMixConfig, CursorConfig, ProjectSchema } from './types';

export interface UserPreset {
  id: string;
  name: string;
  isDefault: boolean;
  createdAt: string;
  theme?: AppTheme;
  appearance: AppearanceConfig;
  cursor: CursorConfig;
  audioMix: AudioMixConfig;
}

const USER_PRESETS_STORAGE_KEY = 'kinocap.userPresets.v1';

export function loadUserPresets(): UserPreset[] {
  if (typeof window === 'undefined') return [];
  try {
    const raw = window.localStorage.getItem(USER_PRESETS_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (item): item is UserPreset =>
        Boolean(item) &&
        typeof item.id === 'string' &&
        typeof item.name === 'string' &&
        Boolean(item.appearance) &&
        Boolean(item.cursor) &&
        Boolean(item.audioMix),
    );
  } catch {
    return [];
  }
}

function persistUserPresets(presets: readonly UserPreset[]): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(USER_PRESETS_STORAGE_KEY, JSON.stringify(presets));
  } catch {
    // Ignore storage quota errors.
  }
}

export function createUserPresetFromProject(
  presets: readonly UserPreset[],
  name: string,
  project: ProjectSchema,
  theme?: AppTheme,
): UserPreset[] {
  const trimmed = name.trim();
  if (!trimmed) return [...presets];
  const nextPreset: UserPreset = {
    id: `preset-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
    name: trimmed,
    isDefault: presets.length === 0,
    createdAt: new Date().toISOString(),
    theme,
    appearance: { ...project.appearance },
    cursor: { ...project.cursor },
    audioMix: { ...project.audioMix },
  };
  const next = [...presets, nextPreset];
  persistUserPresets(next);
  return next;
}

export function setDefaultUserPreset(
  presets: readonly UserPreset[],
  presetId: string,
): UserPreset[] {
  const next = presets.map((item) => ({
    ...item,
    isDefault: item.id === presetId ? !item.isDefault : false,
  }));
  persistUserPresets(next);
  return next;
}

export function deleteUserPreset(
  presets: readonly UserPreset[],
  presetId: string,
): UserPreset[] {
  const next = presets.filter((item) => item.id !== presetId);
  persistUserPresets(next);
  return next;
}

export function getDefaultUserPreset(presets: readonly UserPreset[]): UserPreset | null {
  return presets.find((item) => item.isDefault) ?? null;
}

export function applyUserPresetToProject(
  project: ProjectSchema,
  preset: UserPreset,
): ProjectSchema {
  return {
    ...project,
    appearance: {
      ...project.appearance,
      ...preset.appearance,
    },
    cursor: {
      ...project.cursor,
      ...preset.cursor,
    },
    audioMix: {
      ...project.audioMix,
      ...preset.audioMix,
    },
  };
}

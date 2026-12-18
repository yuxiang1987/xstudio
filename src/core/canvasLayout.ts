// Pure preview canvas aspect-ratio dimension calculation and 220ms cubic transition interpolation.
// Zero DOM dependencies. Aligns with docs/TDD.md:817, docs/PRD.md:212, and prototype/index.html:1578.

import type { AspectRatioPreset } from './types';

export const ASPECT_RATIO_TRANSITION_MS = 220;

export interface CanvasDimensions {
  width: number;
  height: number;
}

const PREVIEW_DIMENSIONS_MAP: Record<AspectRatioPreset, Readonly<CanvasDimensions>> = {
  '16:9': { width: 1280, height: 720 },
  '9:16': { width: 640, height: 1138 },
  '1:1': { width: 800, height: 800 },
  '4:3': { width: 1024, height: 768 },
};

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

export function getPreviewCanvasDimensions(aspectRatio: AspectRatioPreset): CanvasDimensions {
  const dims = PREVIEW_DIMENSIONS_MAP[aspectRatio];
  return { width: dims.width, height: dims.height };
}

export function easeInOutCubic(progress: number): number {
  const u = clamp(progress, 0, 1);
  return u < 0.5 ? 4 * u * u * u : 1 - Math.pow(-2 * u + 2, 3) / 2;
}

export function interpolateCanvasDimensions(
  from: Readonly<CanvasDimensions>,
  to: Readonly<CanvasDimensions>,
  elapsedMs: number,
  durationMs: number = ASPECT_RATIO_TRANSITION_MS,
): CanvasDimensions {
  if (durationMs <= 0 || elapsedMs >= durationMs) {
    return { width: to.width, height: to.height };
  }
  if (elapsedMs <= 0) {
    return { width: from.width, height: from.height };
  }
  const eased = easeInOutCubic(elapsedMs / durationMs);
  return {
    width: Math.max(1, Math.round(from.width + (to.width - from.width) * eased)),
    height: Math.max(1, Math.round(from.height + (to.height - from.height) * eased)),
  };
}

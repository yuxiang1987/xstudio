// Pure preview canvas aspect-ratio dimension calculation and 220ms cubic transition interpolation.
// Zero DOM dependencies. Aligns with docs/TDD.md:817, docs/PRD.md:212, and prototype/index.html:1578.

import type { AspectRatioPreset, ExportResolution } from './types';

export const ASPECT_RATIO_TRANSITION_MS = 220;

export interface CanvasDimensions {
  width: number;
  height: number;
}

const PREVIEW_DIMENSIONS_MAP: Record<Exclude<AspectRatioPreset, 'auto'>, Readonly<CanvasDimensions>> = {
  '16:9': { width: 1280, height: 720 },
  '9:16': { width: 640, height: 1138 },
  '1:1': { width: 800, height: 800 },
  '4:3': { width: 1024, height: 768 },
};

const EXPORT_RESOLUTION_MATRIX: Record<
  ExportResolution,
  Record<Exclude<AspectRatioPreset, 'auto'>, readonly [number, number]>
> = {
  '1080p': {
    '16:9': [1920, 1080],
    '9:16': [1080, 1920],
    '1:1': [1080, 1080],
    '4:3': [1440, 1080],
  },
  '2k': {
    '16:9': [2560, 1440],
    '9:16': [1440, 2560],
    '1:1': [1440, 1440],
    '4:3': [1920, 1440],
  },
  '4k': {
    '16:9': [3840, 2160],
    '9:16': [2160, 3840],
    '1:1': [2160, 2160],
    '4:3': [2880, 2160],
  },
};

const AUTO_EXPORT_BOUNDS: Record<ExportResolution, { maxLong: number; maxShort: number }> = {
  '1080p': { maxLong: 1920, maxShort: 1080 },
  '2k': { maxLong: 2560, maxShort: 1440 },
  '4k': { maxLong: 3840, maxShort: 2160 },
};

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

function toEvenDimension(value: number): number {
  return Math.max(2, Math.round(value / 2) * 2);
}

function fitEvenDimensionsByRatio(
  sourceWidth: number,
  sourceHeight: number,
  maxLong: number,
  maxShort: number,
): CanvasDimensions {
  const safeW = sourceWidth > 0 && Number.isFinite(sourceWidth) ? sourceWidth : 16;
  const safeH = sourceHeight > 0 && Number.isFinite(sourceHeight) ? sourceHeight : 9;
  const isLandscape = safeW >= safeH;
  const longEdge = isLandscape ? safeW : safeH;
  const shortEdge = isLandscape ? safeH : safeW;
  const scale = Math.min(maxLong / longEdge, maxShort / shortEdge);
  return {
    width: toEvenDimension(safeW * scale),
    height: toEvenDimension(safeH * scale),
  };
}

export function getPreviewCanvasDimensions(
  aspectRatio: AspectRatioPreset,
  sourceDims?: Readonly<CanvasDimensions> | null,
): CanvasDimensions {
  if (aspectRatio === 'auto') {
    if (sourceDims && sourceDims.width > 0 && sourceDims.height > 0) {
      return fitEvenDimensionsByRatio(sourceDims.width, sourceDims.height, 1280, 720);
    }
    return { width: 1280, height: 720 };
  }
  const dims = PREVIEW_DIMENSIONS_MAP[aspectRatio];
  return { width: dims.width, height: dims.height };
}

export function resolveExportDimensions(
  resolution: ExportResolution,
  aspectRatio: AspectRatioPreset,
  sourceDims?: Readonly<CanvasDimensions> | null,
): CanvasDimensions {
  if (aspectRatio === 'auto') {
    const bounds = AUTO_EXPORT_BOUNDS[resolution];
    const sw = sourceDims && sourceDims.width > 0 ? sourceDims.width : 1920;
    const sh = sourceDims && sourceDims.height > 0 ? sourceDims.height : 1080;
    return fitEvenDimensionsByRatio(sw, sh, bounds.maxLong, bounds.maxShort);
  }
  const [width, height] = EXPORT_RESOLUTION_MATRIX[resolution][aspectRatio];
  return { width, height };
}

export type GifResolution = '480p' | '720p' | '1080p';

const GIF_RESOLUTION_MATRIX: Record<
  GifResolution,
  Record<Exclude<AspectRatioPreset, 'auto'>, readonly [number, number]>
> = {
  '480p': {
    '16:9': [854, 480],
    '9:16': [480, 854],
    '1:1': [480, 480],
    '4:3': [640, 480],
  },
  '720p': {
    '16:9': [1280, 720],
    '9:16': [720, 1280],
    '1:1': [720, 720],
    '4:3': [960, 720],
  },
  '1080p': {
    '16:9': [1920, 1080],
    '9:16': [1080, 1920],
    '1:1': [1080, 1080],
    '4:3': [1440, 1080],
  },
};

const AUTO_GIF_BOUNDS: Record<GifResolution, { maxLong: number; maxShort: number }> = {
  '480p': { maxLong: 854, maxShort: 480 },
  '720p': { maxLong: 1280, maxShort: 720 },
  '1080p': { maxLong: 1920, maxShort: 1080 },
};

export function resolveGifExportDimensions(
  resolution: GifResolution,
  aspectRatio: AspectRatioPreset,
  sourceDims?: Readonly<CanvasDimensions> | null,
): CanvasDimensions {
  if (aspectRatio === 'auto') {
    const bounds = AUTO_GIF_BOUNDS[resolution];
    const sw = sourceDims && sourceDims.width > 0 ? sourceDims.width : 1280;
    const sh = sourceDims && sourceDims.height > 0 ? sourceDims.height : 720;
    return fitEvenDimensionsByRatio(sw, sh, bounds.maxLong, bounds.maxShort);
  }
  const [width, height] = GIF_RESOLUTION_MATRIX[resolution][aspectRatio];
  return { width, height };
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

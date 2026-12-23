// Single source-of-truth 6-layer composite frame renderer shared by preview Canvas and export OffscreenCanvas.
// Aligns with docs/TDD.md section 8.1.3 (P1-T3 foundational scope).

import type {
  AppearanceConfig,
  BackgroundPresetId,
  CursorClickEffect,
  CursorKind,
  CursorRenderStyle,
  NormalizedPoint,
  ZoomMotionType,
} from '../core/types';
import { computeCardHomographyInverse } from '../core/zoomInterpolator';
import { getPerspectiveRenderer } from './perspectiveRenderer';

export type Render2DContext = CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;

export interface CompositeZoomState {
  scale: number;
  focus: NormalizedPoint;
  motionType?: ZoomMotionType;
  rotateX?: number;
  rotateY?: number;
  rotateZ?: number;
  offsetX?: number;
  offsetY?: number;
}

export interface CompositeCursorState {
  position: NormalizedPoint;
  opacity: number;
  rotationRadians: number;
  pressScale: number;
  clickPhase: number | null;
  style: CursorRenderStyle;
  clickEffect?: CursorClickEffect;
  scale: number;
  cursorKind?: CursorKind;
}

export interface CompositeScene {
  width: number;
  height: number;
  sourceWidth: number;
  sourceHeight: number;
  appearance: AppearanceConfig;
  zoom: CompositeZoomState;
  cursor: CompositeCursorState | null;
  readonly outputTimeSec?: number;
}

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export const REFERENCE_SHORT_EDGE = 720;
export const REFERENCE_PADDING_WIDTH = 1280;
export const MIN_VISIBLE_CARD_EDGE_RATIO = 0.2;
export const DEFAULT_BORDER_COLOR = '#FFFFFF';
export const MAX_BORDER_WIDTH = 24;
const CURSOR_VISIBILITY_EPSILON = 0.001;

interface CachedShadowLayer {
  key: string;
  canvas: OffscreenCanvas;
  margin: number;
}

let cachedShadowLayer: CachedShadowLayer | null = null;

interface ReusableCardLayer {
  canvas: OffscreenCanvas | HTMLCanvasElement;
  ctx: Render2DContext;
  width: number;
  height: number;
}

export type CardLayerFactory = (
  width: number,
  height: number,
) => { canvas: OffscreenCanvas | HTMLCanvasElement; ctx: Render2DContext } | null;

function defaultCreateCardLayer(
  width: number,
  height: number,
): { canvas: OffscreenCanvas | HTMLCanvasElement; ctx: Render2DContext } | null {
  if (typeof OffscreenCanvas !== 'undefined') {
    try {
      const canvas = new OffscreenCanvas(width, height);
      const ctx = canvas.getContext('2d');
      if (ctx) {
        return { canvas, ctx };
      }
    } catch {
      // Fall through to HTMLCanvasElement if OffscreenCanvas is unavailable.
    }
  }
  if (typeof document !== 'undefined' && typeof document.createElement === 'function') {
    const canvas = document.createElement('canvas');
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext('2d');
    if (ctx) {
      return { canvas, ctx };
    }
  }
  return null;
}

let cardLayerFactory: CardLayerFactory = defaultCreateCardLayer;
let reusableCardLayer: ReusableCardLayer | null = null;

function getReusableCardLayer(width: number, height: number): ReusableCardLayer | null {
  const targetW = Math.max(1, Math.round(width));
  const targetH = Math.max(1, Math.round(height));
  if (!reusableCardLayer) {
    const created = cardLayerFactory(targetW, targetH);
    if (!created) {
      return null;
    }
    reusableCardLayer = {
      canvas: created.canvas,
      ctx: created.ctx,
      width: targetW,
      height: targetH,
    };
    return reusableCardLayer;
  }

  if (reusableCardLayer.width !== targetW || reusableCardLayer.height !== targetH) {
    reusableCardLayer.canvas.width = targetW;
    reusableCardLayer.canvas.height = targetH;
    reusableCardLayer.width = targetW;
    reusableCardLayer.height = targetH;
  }
  return reusableCardLayer;
}

export function setCardLayerFactoryForTests(factory: CardLayerFactory | null): void {
  cardLayerFactory = factory ?? defaultCreateCardLayer;
  reusableCardLayer = null;
}

function drawRoundedCardShadow(
  ctx: Render2DContext,
  cardX: number,
  cardY: number,
  cardW: number,
  cardH: number,
  cornerRadius: number,
  shadowStrength: number,
  scaleFactor: number,
): void {
  const shadowBlur = 42 * shadowStrength * scaleFactor;
  const shadowOffsetY = 18 * shadowStrength * scaleFactor;
  const shadowColor = `rgba(0, 0, 0, ${0.48 * shadowStrength})`;

  if (typeof OffscreenCanvas !== 'undefined' && cardW > 0 && cardH > 0) {
    const key = `${cardW.toFixed(2)}:${cardH.toFixed(2)}:${cornerRadius.toFixed(2)}:${shadowStrength.toFixed(4)}:${scaleFactor.toFixed(4)}`;
    if (!cachedShadowLayer || cachedShadowLayer.key !== key) {
      const margin = Math.ceil(shadowBlur * 2 + shadowOffsetY);
      const cw = Math.ceil(cardW + margin * 2);
      const ch = Math.ceil(cardH + margin * 2);
      const off = new OffscreenCanvas(cw, ch);
      const octx = off.getContext('2d', { willReadFrequently: true });
      if (octx) {
        traceRoundedRect(octx, margin, margin, cardW, cardH, cornerRadius);
        octx.fillStyle = '#0b0f17';
        octx.shadowColor = shadowColor;
        octx.shadowBlur = shadowBlur;
        octx.shadowOffsetX = 0;
        octx.shadowOffsetY = shadowOffsetY;
        octx.fill();
        cachedShadowLayer = { key, canvas: off, margin };
      }
    }
    if (cachedShadowLayer && cachedShadowLayer.key === key) {
      ctx.drawImage(
        cachedShadowLayer.canvas,
        cardX - cachedShadowLayer.margin,
        cardY - cachedShadowLayer.margin,
      );
      return;
    }
  }

  ctx.save();
  traceRoundedRect(ctx, cardX, cardY, cardW, cardH, cornerRadius);
  ctx.fillStyle = '#0b0f17';
  ctx.shadowColor = shadowColor;
  ctx.shadowBlur = shadowBlur;
  ctx.shadowOffsetX = 0;
  ctx.shadowOffsetY = shadowOffsetY;
  ctx.fill();
  ctx.restore();
}

export const BACKGROUND_STOPS: Record<BackgroundPresetId, readonly [string, string, string]> = {
  ocean: ['#0F2027', '#203A43', '#2C5364'],
  cobalt: ['#0B1F4D', '#18479E', '#3A7BD5'],
  sunset: ['#2B1B2E', '#8E3A3E', '#DA7A52'],
  forest: ['#132A24', '#264E46', '#4A7C6F'],
  warmpaper: ['#EAE8E1', '#F5F4EF', '#E2DFD6'],
  slate: ['#1C1C1E', '#2C2C2E', '#3A3A3C'],
  violet: ['#1A1334', '#3D2B78', '#6B4C9A'],
  mint: ['#D9E4DC', '#EDF2EE', '#C7D8CD'],
};

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

function traceRoundedRect(
  ctx: Render2DContext,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): void {
  const r = Math.min(Math.max(0, radius), width * 0.5, height * 0.5);
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.arcTo(x + width, y, x + width, y + height, r);
  ctx.arcTo(x + width, y + height, x, y + height, r);
  ctx.arcTo(x, y + height, x, y, r);
  ctx.arcTo(x, y, x + width, y, r);
  ctx.closePath();
}

export function computeContainedRect(
  containerX: number,
  containerY: number,
  containerWidth: number,
  containerHeight: number,
  sourceWidth: number,
  sourceHeight: number,
): Rect {
  if (containerWidth <= 0 || containerHeight <= 0) {
    return { x: containerX, y: containerY, width: 0, height: 0 };
  }
  const aspect =
    sourceWidth > 0 && sourceHeight > 0 ? sourceWidth / sourceHeight : containerWidth / containerHeight;
  let width: number;
  let height: number;
  if (containerWidth / containerHeight >= aspect) {
    height = containerHeight;
    width = containerHeight * aspect;
  } else {
    width = containerWidth;
    height = containerWidth / aspect;
  }
  return {
    x: containerX + (containerWidth - width) * 0.5,
    y: containerY + (containerHeight - height) * 0.5,
    width,
    height,
  };
}

export function fitCardRect(
  canvasWidth: number,
  canvasHeight: number,
  sourceWidth: number,
  sourceHeight: number,
  requestedPadding: number,
  reservedHeaderHeight: number = 0,
): Rect {
  const shortEdge = Math.min(canvasWidth, canvasHeight);
  const minEdge = MIN_VISIBLE_CARD_EDGE_RATIO * shortEdge;
  const aspect =
    sourceWidth > 0 && sourceHeight > 0 ? sourceWidth / sourceHeight : canvasWidth / canvasHeight;
  const headerReserve = Math.max(0, reservedHeaderHeight);

  const computeSize = (pad: number): { width: number; height: number } => {
    const availW = Math.max(0, canvasWidth - pad * 2);
    const availH = Math.max(0, canvasHeight - pad * 2);
    if (availW <= 0 || availH <= 0) {
      return { width: 0, height: 0 };
    }
    const effectiveHeader = Math.min(headerReserve, availH * 0.3);
    const contentAvailH = Math.max(0, availH - effectiveHeader);
    if (contentAvailH <= 0) {
      return { width: availW, height: availH };
    }
    if (availW / contentAvailH >= aspect) {
      return { width: contentAvailH * aspect, height: contentAvailH + effectiveHeader };
    }
    return { width: availW, height: availW / aspect + effectiveHeader };
  };

  const maxPad = Math.max(0, shortEdge * 0.5 - 1);
  let pad = clamp(requestedPadding, 0, maxPad);
  let size = computeSize(pad);

  if (Math.min(size.width, size.height) < minEdge) {
    const fullSize = computeSize(0);
    if (Math.min(fullSize.width, fullSize.height) <= minEdge) {
      // Even at zero padding the aspect-locked card cannot reach minEdge; keep strict aspect ratio without stretching.
      size = fullSize;
    } else {
      // Binary-search the largest padding <= pad keeping Math.min(cardW, cardH) >= minEdge.
      let low = 0;
      let high = pad;
      for (let i = 0; i < 24; i += 1) {
        const mid = (low + high) * 0.5;
        const candidate = computeSize(mid);
        if (Math.min(candidate.width, candidate.height) >= minEdge) {
          low = mid;
        } else {
          high = mid;
        }
      }
      pad = low;
      size = computeSize(pad);
    }
  }

  return {
    x: (canvasWidth - size.width) * 0.5,
    y: (canvasHeight - size.height) * 0.5,
    width: size.width,
    height: size.height,
  };
}

function drawBackgroundLayer(
  ctx: Render2DContext,
  width: number,
  height: number,
  backgroundId: BackgroundPresetId,
): void {
  const stops = BACKGROUND_STOPS[backgroundId];
  const gradient = ctx.createLinearGradient(0, 0, width, height);
  gradient.addColorStop(0, stops[0]);
  gradient.addColorStop(0.5, stops[1]);
  gradient.addColorStop(1, stops[2]);
  ctx.fillStyle = gradient;
  ctx.fillRect(0, 0, width, height);
}

function getRawHeaderHeight(
  frameStyle: AppearanceConfig['frameStyle'],
  scaleFactor: number,
): number {
  if (frameStyle === 'none') {
    return 0;
  }
  return (frameStyle === 'browser' ? 34 : 30) * scaleFactor;
}

function drawFrameHeader(
  ctx: Render2DContext,
  cardX: number,
  cardY: number,
  cardW: number,
  cardH: number,
  frameStyle: AppearanceConfig['frameStyle'],
  scaleFactor: number,
): number {
  if (frameStyle === 'none') {
    return 0;
  }

  const rawHeaderH = getRawHeaderHeight(frameStyle, scaleFactor);
  const headerH = Math.min(rawHeaderH, cardH * 0.3);
  if (headerH <= 0) {
    return 0;
  }

  ctx.save();
  ctx.fillStyle = frameStyle === 'browser' ? '#2D303A' : '#24262E';
  ctx.fillRect(cardX, cardY, cardW, headerH);

  const centerY = cardY + headerH * 0.5;

  if (frameStyle === 'browser') {
    const dotRadius = Math.max(2, 4 * scaleFactor);
    const dotGap = 14 * scaleFactor;
    const startX = cardX + 16 * scaleFactor;
    const colors = ['#FF5F56', '#FFBD2E', '#27C93F'];
    for (let i = 0; i < colors.length; i += 1) {
      ctx.fillStyle = colors[i];
      ctx.beginPath();
      ctx.arc(startX + i * dotGap, centerY, dotRadius, 0, Math.PI * 2);
      ctx.fill();
    }
    const barW = Math.min(cardW * 0.44, 280 * scaleFactor);
    const barH = Math.max(4, headerH * 0.52);
    traceRoundedRect(
      ctx,
      cardX + (cardW - barW) * 0.5,
      cardY + (headerH - barH) * 0.5,
      barW,
      barH,
      barH * 0.5,
    );
    ctx.fillStyle = 'rgba(255, 255, 255, 0.1)';
    ctx.fill();
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.08)';
    ctx.lineWidth = Math.max(1, scaleFactor);
    ctx.stroke();
  } else {
    // Windows 11 modern titlebar: subtle left title pill and vector minimize/maximize/close glyphs.
    const pillW = Math.min(cardW * 0.24, 140 * scaleFactor);
    const pillH = Math.max(3, 6 * scaleFactor);
    if (pillW > 12 * scaleFactor) {
      traceRoundedRect(ctx, cardX + 16 * scaleFactor, centerY - pillH * 0.5, pillW, pillH, pillH * 0.5);
      ctx.fillStyle = 'rgba(255, 255, 255, 0.18)';
      ctx.fill();
    }

    const iconSize = Math.min(9 * scaleFactor, headerH * 0.34);
    const half = iconSize * 0.5;
    const stepX = 28 * scaleFactor;
    const closeCx = cardX + cardW - 20 * scaleFactor;
    const maxCx = closeCx - stepX;
    const minCx = maxCx - stepX;

    ctx.strokeStyle = 'rgba(255, 255, 255, 0.68)';
    ctx.lineWidth = Math.max(1, 1.35 * scaleFactor);
    ctx.lineCap = 'round';
    ctx.lineJoin = 'round';

    // Minimize
    ctx.beginPath();
    ctx.moveTo(minCx - half, centerY);
    ctx.lineTo(minCx + half, centerY);
    ctx.stroke();

    // Maximize
    ctx.strokeRect(maxCx - half, centerY - half, iconSize, iconSize);

    // Close
    ctx.beginPath();
    ctx.moveTo(closeCx - half, centerY - half);
    ctx.lineTo(closeCx + half, centerY + half);
    ctx.moveTo(closeCx + half, centerY - half);
    ctx.lineTo(closeCx - half, centerY + half);
    ctx.stroke();
  }

  ctx.fillStyle = 'rgba(255, 255, 255, 0.08)';
  const borderH = Math.max(1, scaleFactor);
  ctx.fillRect(cardX, cardY + headerH - borderH, cardW, borderH);
  ctx.restore();
  return headerH;
}

type VectorCursorKey = Exclude<CursorKind, 'other'>;

const CURSOR_SVG_PATHS: Record<VectorCursorKey, string> = {
  // Tip at (0, 0)
  arrow: 'M 0 0 L 0 19.5 L 4.8 15.1 L 8.2 21.8 L 10.9 20.5 L 7.5 13.7 L 13.6 13.7 Z',
  // Center at (0, 0)
  ibeam: 'M -5 -9 H 5 V -7 H 1.2 V 7 H 5 V 9 H -5 V 7 H -1.2 V -7 H -5 Z',
  // Index fingertip at (0, 0)
  hand: 'M 0 0 C -1.4 0 -2.2 1.0 -2.2 2.4 V 11.2 L -4.6 9.2 C -5.6 8.3 -7.1 8.5 -7.9 9.5 C -8.6 10.4 -8.4 11.8 -7.5 12.6 L -1.8 18.8 C -0.8 19.9 0.6 20.5 2.1 20.5 H 7.6 C 10.2 20.5 12.0 18.5 12.0 15.9 V 10.4 C 12.0 9.0 10.9 8.0 9.6 8.0 C 9.0 8.0 8.5 8.2 8.1 8.6 V 8.0 C 8.1 6.7 7.0 5.7 5.7 5.7 C 5.1 5.7 4.6 5.9 4.2 6.3 V 5.9 C 4.2 4.6 3.2 3.7 2.0 3.7 V 2.4 C 2.0 1.0 1.3 0 0 0 Z',
  // Intersection center at (0, 0)
  crosshair: 'M -1.3 -10 H 1.3 V -1.3 H 10 V 1.3 H 1.3 V 10 H -1.3 V 1.3 H -10 V -1.3 H -1.3 Z',
  // Hourglass center at (0, 0)
  wait: 'M -6.5 -9 H 6.5 V -6.8 L 1.8 -0.8 V 0.8 L 6.5 6.8 V 9 H -6.5 V 6.8 L -1.8 0.8 V -0.8 L -6.5 -6.8 Z',
};

let cachedCursorPaths: Record<VectorCursorKey, Path2D> | null = null;

function getCursorPath(kind: CursorKind | undefined): Path2D | null {
  if (typeof Path2D === 'undefined') {
    return null;
  }
  if (!cachedCursorPaths) {
    cachedCursorPaths = {
      arrow: new Path2D(CURSOR_SVG_PATHS.arrow),
      ibeam: new Path2D(CURSOR_SVG_PATHS.ibeam),
      hand: new Path2D(CURSOR_SVG_PATHS.hand),
      crosshair: new Path2D(CURSOR_SVG_PATHS.crosshair),
      wait: new Path2D(CURSOR_SVG_PATHS.wait),
    };
  }
  const key: VectorCursorKey =
    kind && kind !== 'other' && kind in cachedCursorPaths ? kind : 'arrow';
  return cachedCursorPaths[key];
}

const SPARK_ANGLES = [0.2, 1.15, 2.2, 3.15, 4.25, 5.35] as const;
const SPARK_COLORS = ['#F29166', '#60A5FA', '#FBBF24', '#34D399', '#F472B6', '#A78BFA'] as const;

function drawClickEffectLayer(
  ctx: Render2DContext,
  cx: number,
  cy: number,
  phase: number,
  opacity: number,
  effect: CursorClickEffect,
  scaleFactor: number,
): void {
  if (effect === 'press') {
    return;
  }
  const fade = clamp(opacity * (1 - phase), 0, 1);
  if (fade <= CURSOR_VISIBILITY_EPSILON) {
    return;
  }

  ctx.save();
  if (effect === 'ring') {
    const rippleRadius = (10 + phase * 34) * scaleFactor;
    ctx.globalAlpha = clamp(fade * 0.85, 0, 1);
    ctx.strokeStyle = '#DA7A52';
    ctx.lineWidth = Math.max(1.5, 2.8 * scaleFactor);
    ctx.beginPath();
    ctx.arc(cx, cy, rippleRadius, 0, Math.PI * 2);
    ctx.stroke();
  } else if (effect === 'doubleRing') {
    const r1 = (9 + phase * 34) * scaleFactor;
    ctx.globalAlpha = clamp(fade * 0.88, 0, 1);
    ctx.strokeStyle = '#F29166';
    ctx.lineWidth = Math.max(1.4, 2.4 * scaleFactor);
    ctx.beginPath();
    ctx.arc(cx, cy, r1, 0, Math.PI * 2);
    ctx.stroke();

    if (phase > 0.14) {
      const p2 = clamp((phase - 0.14) / 0.86, 0, 1);
      const r2 = (8 + p2 * 36) * scaleFactor;
      ctx.globalAlpha = clamp(opacity * (1 - p2) * 0.72, 0, 1);
      ctx.strokeStyle = '#FAFAF9';
      ctx.lineWidth = Math.max(1.1, 1.8 * scaleFactor);
      ctx.beginPath();
      ctx.arc(cx, cy, r2, 0, Math.PI * 2);
      ctx.stroke();
    }
  } else if (effect === 'halo') {
    const r = (12 + phase * 24) * scaleFactor;
    ctx.globalAlpha = clamp(fade * 0.52, 0, 1);
    ctx.fillStyle = '#F29166';
    ctx.beginPath();
    ctx.arc(cx, cy, r, 0, Math.PI * 2);
    ctx.fill();
  } else if (effect === 'burst') {
    const innerR = (8 + phase * 10) * scaleFactor;
    const outerR = (16 + phase * 24) * scaleFactor;
    ctx.globalAlpha = clamp(fade * 0.92, 0, 1);
    ctx.strokeStyle = '#FBBF24';
    ctx.lineWidth = Math.max(1.5, 2.4 * scaleFactor);
    ctx.lineCap = 'round';
    for (let i = 0; i < 8; i += 1) {
      const angle = (i * Math.PI) / 4 + phase * 0.25;
      ctx.beginPath();
      ctx.moveTo(cx + Math.cos(angle) * innerR, cy + Math.sin(angle) * innerR);
      ctx.lineTo(cx + Math.cos(angle) * outerR, cy + Math.sin(angle) * outerR);
      ctx.stroke();
    }
  } else if (effect === 'sparks') {
    ctx.globalAlpha = clamp(fade * 0.95, 0, 1);
    for (let i = 0; i < SPARK_ANGLES.length; i += 1) {
      const angle = SPARK_ANGLES[i];
      const dist = (8 + phase * (28 + (i % 3) * 6)) * scaleFactor;
      const dotR = Math.max(1.4, (3.2 - phase * 1.4) * scaleFactor);
      ctx.fillStyle = SPARK_COLORS[i];
      ctx.beginPath();
      ctx.arc(cx + Math.cos(angle) * dist, cy + Math.sin(angle) * dist, dotR, 0, Math.PI * 2);
      ctx.fill();
    }
  }
  ctx.restore();
}

function drawCursorLayer(
  ctx: Render2DContext,
  cursor: CompositeCursorState,
  contentX: number,
  contentY: number,
  contentW: number,
  contentH: number,
  scaleFactor: number,
): void {
  if (cursor.opacity <= CURSOR_VISIBILITY_EPSILON || cursor.style === 'hidden') {
    return;
  }
  // Hide out-of-bounds cursor samples per docs/PRD.md:172.
  if (
    cursor.position.x < 0 ||
    cursor.position.x > 1 ||
    cursor.position.y < 0 ||
    cursor.position.y > 1
  ) {
    return;
  }

  const cx = contentX + cursor.position.x * contentW;
  const cy = contentY + cursor.position.y * contentH;

  if (cursor.clickPhase !== null && cursor.clickPhase >= 0 && cursor.clickPhase <= 1) {
    drawClickEffectLayer(
      ctx,
      cx,
      cy,
      cursor.clickPhase,
      cursor.opacity,
      cursor.clickEffect ?? 'ring',
      scaleFactor,
    );
  }

  ctx.save();
  ctx.globalAlpha = clamp(cursor.opacity, 0, 1);
  ctx.translate(cx, cy);
  ctx.rotate(cursor.rotationRadians);
  const drawScale = Math.max(0.1, cursor.scale) * Math.max(0.1, cursor.pressScale) * scaleFactor;
  ctx.scale(drawScale, drawScale);

  if (cursor.style === 'dot') {
    // Translucent accent fill with crisp white outline ring per docs/PRD.md:177.
    ctx.fillStyle = 'rgba(218, 122, 82, 0.88)';
    ctx.strokeStyle = '#FFFFFF';
    ctx.lineWidth = 2.5;
    ctx.beginPath();
    ctx.arc(0, 0, 11, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
  } else if (cursor.style === 'white') {
    const path = getCursorPath(cursor.cursorKind);
    ctx.fillStyle = '#FFFFFF';
    ctx.strokeStyle = '#18181B';
    ctx.lineWidth = 1.2;
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    if (path) {
      ctx.stroke(path);
      ctx.fill(path);
    }
  } else if (cursor.style === 'terracotta') {
    const grad = ctx.createLinearGradient(0, 0, 14, 20);
    grad.addColorStop(0, '#F29166');
    grad.addColorStop(1, '#C4633F');
    ctx.fillStyle = grad;
    ctx.strokeStyle = '#FFFFFF';
    ctx.lineWidth = 1.7;
    ctx.lineJoin = 'round';
    ctx.beginPath();
    ctx.moveTo(0, 0);
    ctx.lineTo(0, 19);
    ctx.lineTo(5.5, 14.2);
    ctx.lineTo(13.8, 13.4);
    ctx.closePath();
    ctx.fill();
    ctx.stroke();
  } else if (cursor.style === 'gradient') {
    const grad = ctx.createLinearGradient(0, 0, 16, 20);
    grad.addColorStop(0, '#60A5FA');
    grad.addColorStop(0.5, '#A78BFA');
    grad.addColorStop(1, '#F472B6');
    ctx.fillStyle = grad;
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.9)';
    ctx.lineWidth = 1.5;
    ctx.lineJoin = 'round';
    ctx.beginPath();
    ctx.moveTo(0, 0);
    ctx.lineTo(15.5, 12.2);
    ctx.lineTo(7.4, 13.5);
    ctx.lineTo(2.4, 19.5);
    ctx.closePath();
    ctx.fill();
    ctx.stroke();
  } else if (cursor.style === 'pencil') {
    ctx.save();
    ctx.rotate(-Math.PI / 4);
    ctx.fillStyle = '#FDE68A';
    ctx.strokeStyle = '#18181B';
    ctx.lineWidth = 1.2;
    ctx.beginPath();
    ctx.moveTo(0, 0);
    ctx.lineTo(3.5, 6);
    ctx.lineTo(-3.5, 6);
    ctx.closePath();
    ctx.fill();
    ctx.stroke();

    ctx.fillStyle = '#18181B';
    ctx.beginPath();
    ctx.moveTo(0, 0);
    ctx.lineTo(1.3, 2.4);
    ctx.lineTo(-1.3, 2.4);
    ctx.closePath();
    ctx.fill();

    ctx.fillStyle = '#FBBF24';
    ctx.fillRect(-3.5, 6, 7, 13);
    ctx.strokeRect(-3.5, 6, 7, 13);

    ctx.fillStyle = '#F87171';
    ctx.fillRect(-3.5, 19, 7, 3.6);
    ctx.strokeRect(-3.5, 19, 7, 3.6);
    ctx.restore();
  } else if (cursor.style === 'hand') {
    const path = getCursorPath('hand');
    ctx.fillStyle = '#FFFFFF';
    ctx.strokeStyle = '#18181B';
    ctx.lineWidth = 1.5;
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    if (path) {
      ctx.fill(path);
      ctx.stroke(path);
    }
  } else if (cursor.style === 'neon') {
    const path = getCursorPath(cursor.cursorKind);
    if (path) {
      ctx.save();
      ctx.translate(2.6, 2.2);
      ctx.fillStyle = 'rgba(34, 211, 238, 0.78)';
      ctx.fill(path);
      ctx.restore();

      ctx.save();
      ctx.translate(1.3, 1.1);
      ctx.fillStyle = 'rgba(236, 72, 153, 0.78)';
      ctx.fill(path);
      ctx.restore();

      ctx.fillStyle = '#FFFFFF';
      ctx.strokeStyle = '#18181B';
      ctx.lineWidth = 1.3;
      ctx.lineJoin = 'round';
      ctx.fill(path);
      ctx.stroke(path);
    }
  } else {
    const path = getCursorPath(cursor.cursorKind);
    ctx.fillStyle = '#18181B';
    ctx.strokeStyle = '#FFFFFF';
    ctx.lineWidth = 1.2;
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    if (path) {
      ctx.stroke(path);
      ctx.fill(path);
    }
  }

  ctx.restore();
}

function drawCardCompositeLayers(
  ctx: Render2DContext,
  frameImageSource: CanvasImageSource | null,
  scene: CompositeScene,
  card: Rect,
  scaleFactor: number,
  showBackground: boolean,
  borderWidth: number,
  borderColor: string,
): void {
  const { sourceWidth, sourceHeight, appearance, cursor } = scene;

  // Layer 3: rounded shadow base and clip region.
  const cornerRadius = Math.max(0, appearance.cornerRadius) * scaleFactor;
  const shadowStrength = showBackground ? clamp(appearance.shadowIntensity, 0, 100) / 100 : 0;
  if (shadowStrength > 0) {
    drawRoundedCardShadow(
      ctx,
      card.x,
      card.y,
      card.width,
      card.height,
      cornerRadius,
      shadowStrength,
      scaleFactor,
    );
  }

  ctx.save();
  traceRoundedRect(ctx, card.x, card.y, card.width, card.height, cornerRadius);
  ctx.clip();

  // Layer 4: mockup frame header.
  const headerH = drawFrameHeader(
    ctx,
    card.x,
    card.y,
    card.width,
    card.height,
    appearance.frameStyle,
    scaleFactor,
  );

  // Layer 5: source video frame drawn aspect-locked inside the content region.
  const contentY = card.y + headerH;
  const contentH = Math.max(0, card.height - headerH);
  ctx.fillStyle = '#0b0f17';
  ctx.fillRect(card.x, contentY, card.width, contentH);
  const videoRect = computeContainedRect(
    card.x,
    contentY,
    card.width,
    contentH,
    sourceWidth,
    sourceHeight,
  );
  if (frameImageSource !== null && videoRect.width > 0 && videoRect.height > 0) {
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(frameImageSource, videoRect.x, videoRect.y, videoRect.width, videoRect.height);
  }

  // Optional inner border clipped strictly inside the rounded card contour.
  if (borderWidth > 0) {
    const scaledBorder = borderWidth * scaleFactor;
    ctx.save();
    traceRoundedRect(ctx, card.x, card.y, card.width, card.height, cornerRadius);
    ctx.strokeStyle = borderColor;
    ctx.lineWidth = scaledBorder * 2;
    ctx.stroke();
    ctx.restore();
  }

  ctx.restore(); // End Layer 3 clip.

  // Layer 6: vector cursor and click ripple aligned with the aspect-locked video rect.
  if (cursor !== null && cursor.opacity > CURSOR_VISIBILITY_EPSILON) {
    drawCursorLayer(
      ctx,
      cursor,
      videoRect.x,
      videoRect.y,
      videoRect.width,
      videoRect.height,
      scaleFactor,
    );
  }
}

export function renderCompositeFrame(
  ctx: Render2DContext,
  frameImageSource: CanvasImageSource | null,
  scene: CompositeScene,
): void {
  const { width, height, sourceWidth, sourceHeight, appearance, zoom } = scene;
  if (width <= 0 || height <= 0) {
    return;
  }

  const scaleFactor = Math.min(width, height) / REFERENCE_SHORT_EDGE;
  const showBackground = appearance.showBackground !== false;
  const borderWidth = clamp(
    typeof appearance.borderWidth === 'number' && Number.isFinite(appearance.borderWidth)
      ? appearance.borderWidth
      : 0,
    0,
    MAX_BORDER_WIDTH,
  );
  const borderColor =
    typeof appearance.borderColor === 'string' && appearance.borderColor.trim().length > 0
      ? appearance.borderColor.trim()
      : DEFAULT_BORDER_COLOR;

  // Layer 1: diagonal gradient background (or solid black base when background is disabled).
  ctx.save();
  if (showBackground) {
    drawBackgroundLayer(ctx, width, height, appearance.backgroundId);
  } else {
    ctx.fillStyle = '#000000';
    ctx.fillRect(0, 0, width, height);
  }
  ctx.restore();

  // Layer 2: minimum visible card edge protection and camera zoom + 2D/3D perspective transform.
  const rawHeaderH = getRawHeaderHeight(appearance.frameStyle, scaleFactor);
  const requestedPadding = showBackground
    ? appearance.padding * (width / REFERENCE_PADDING_WIDTH)
    : 0;
  const card = fitCardRect(
    width,
    height,
    sourceWidth,
    sourceHeight,
    requestedPadding,
    rawHeaderH,
  );
  const zoomScale = Math.max(1, zoom.scale);
  const focusX = card.x + clamp(zoom.focus.x, 0, 1) * card.width;
  const focusY = card.y + clamp(zoom.focus.y, 0, 1) * card.height;
  const halfVisibleW = width / (2 * zoomScale);
  const halfVisibleH = height / (2 * zoomScale);
  const anchorX = clamp(focusX, halfVisibleW, width - halfVisibleW);
  const anchorY = clamp(focusY, halfVisibleH, height - halfVisibleH);

  const rotateX = typeof zoom.rotateX === 'number' && Number.isFinite(zoom.rotateX) ? zoom.rotateX : 0;
  const rotateY = typeof zoom.rotateY === 'number' && Number.isFinite(zoom.rotateY) ? zoom.rotateY : 0;
  const rotateZ = typeof zoom.rotateZ === 'number' && Number.isFinite(zoom.rotateZ) ? zoom.rotateZ : 0;
  const offsetX = typeof zoom.offsetX === 'number' && Number.isFinite(zoom.offsetX) ? zoom.offsetX : 0;
  const offsetY = typeof zoom.offsetY === 'number' && Number.isFinite(zoom.offsetY) ? zoom.offsetY : 0;

  const has3DAngles =
    Math.abs(rotateX) > 1e-6 || Math.abs(rotateY) > 1e-6 || Math.abs(rotateZ) > 1e-6;
  const isPerspective = zoom.motionType === '3d' || has3DAngles;

  if (isPerspective) {
    const perspectiveRenderer = getPerspectiveRenderer();
    if (perspectiveRenderer.isAvailable()) {
      const cardLayer = getReusableCardLayer(width, height);
      if (cardLayer) {
        cardLayer.ctx.clearRect(0, 0, cardLayer.width, cardLayer.height);
        drawCardCompositeLayers(
          cardLayer.ctx,
          frameImageSource,
          scene,
          card,
          scaleFactor,
          showBackground,
          borderWidth,
          borderColor,
        );

        const invH = computeCardHomographyInverse({
          width,
          height,
          scale: zoomScale,
          anchorX,
          anchorY,
          rotateX,
          rotateY,
          rotateZ,
          offsetX,
          offsetY,
        });
        const warped = perspectiveRenderer.warp(cardLayer.canvas, width, height, invH);
        if (warped !== null) {
          ctx.drawImage(warped, 0, 0);
          return;
        }
      }
    }

    // Safe fallback to 2D affine transform when WebGL2 or offscreen canvas is unavailable.
    ctx.save();
    ctx.translate(width * 0.5 + offsetX * width, height * 0.5 + offsetY * height);
    if (Math.abs(rotateZ) > 1e-6) {
      ctx.rotate((rotateZ * Math.PI) / 180);
    }
    ctx.scale(zoomScale, zoomScale);
    ctx.translate(-anchorX, -anchorY);
    drawCardCompositeLayers(
      ctx,
      frameImageSource,
      scene,
      card,
      scaleFactor,
      showBackground,
      borderWidth,
      borderColor,
    );
    ctx.restore();
    return;
  }

  // Zero-overhead 2D direct Canvas2D path.
  ctx.save();
  ctx.translate(width * 0.5 + offsetX * width, height * 0.5 + offsetY * height);
  if (appearance.tilt3D) {
    const t = typeof scene.outputTimeSec === 'number' && Number.isFinite(scene.outputTimeSec)
      ? scene.outputTimeSec
      : 0;
    const skew = Math.sin(t * 0.6) * 0.018;
    ctx.transform(0.97, skew, -0.025, 0.96, 0, 0);
  }
  ctx.scale(zoomScale, zoomScale);
  ctx.translate(-anchorX, -anchorY);
  drawCardCompositeLayers(
    ctx,
    frameImageSource,
    scene,
    card,
    scaleFactor,
    showBackground,
    borderWidth,
    borderColor,
  );
  ctx.restore(); // End Layer 2 camera transform.
}

// Pure zoom enter/exit transition interpolator with zero DOM dependencies.

import type {
  Motion3DIntensity,
  Motion3DTiltPreset,
  NormalizedPoint,
  ZoomClip,
  ZoomEasing,
  ZoomMotionType,
} from './types';

export const MAX_ZOOM_TRANSITION_RATIO = 0.45;
export const MIN_ZOOM_SCALE = 1.0;
export const MAX_ZOOM_SCALE = 4.0;
export const PERSPECTIVE_FOCAL_FACTOR = 1.65;
export const MAX_CUSTOM_ROTATE_X_DEG = 25.0;
export const MAX_CUSTOM_ROTATE_Y_DEG = 25.0;
export const MAX_CUSTOM_ROTATE_Z_DEG = 15.0;
export const MAX_MANUAL_OFFSET = 0.35;

const MOTION_3D_INTENSITY_MAX_DEG: Record<Motion3DIntensity, number> = {
  subtle: 7.0,
  default: 13.0,
  strong: 20.0,
};

const TILT_AUTO_RX_SLOPE = 0.72;
const TILT_AUTO_RX_BIAS = 0.14;
const TILT_AUTO_RY_SLOPE = 0.85;
const TILT_AUTO_RY_BIAS = 0.22;
const TILT_AUTO_RZ_SLOPE = 0.12;
const DETERMINANT_EPSILON = 1e-12;
const DEG_TO_RAD = Math.PI / 180;

const SPRING_DAMPING_RATIO = 0.96;
const SPRING_OMEGA = 10;
const SPRING_OMEGA_D = SPRING_OMEGA * Math.sqrt(1 - SPRING_DAMPING_RATIO * SPRING_DAMPING_RATIO);

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

function normalizeZero(value: number): number {
  return value === 0 ? 0 : value;
}

function rawSpringResponse(t: number): number {
  const decay = Math.exp(-SPRING_DAMPING_RATIO * SPRING_OMEGA * t);
  const cosTerm = Math.cos(SPRING_OMEGA_D * t);
  const sinTerm =
    ((SPRING_DAMPING_RATIO * SPRING_OMEGA) / SPRING_OMEGA_D) * Math.sin(SPRING_OMEGA_D * t);
  return 1 - decay * (cosTerm + sinTerm);
}

const SPRING_END_VALUE = rawSpringResponse(1);

export interface EffectiveZoomDurations {
  enterDuration: number;
  exitDuration: number;
}

export interface EvaluatedZoomState {
  scale: number;
  focus: NormalizedPoint;
  activeClip: ZoomClip | null;
  progress: number;
}

export interface EulerAngles3D {
  rotateX: number;
  rotateY: number;
  rotateZ: number;
}

export interface EvaluatedZoomMotionState extends EvaluatedZoomState {
  motionType: ZoomMotionType;
  rotateX: number;
  rotateY: number;
  rotateZ: number;
  offsetX: number;
  offsetY: number;
}

/** Row-major 3x3 matrix `[m00, m01, m02, m10, m11, m12, m20, m21, m22]`. */
export type Mat3 = readonly [
  number,
  number,
  number,
  number,
  number,
  number,
  number,
  number,
  number,
];

export interface CardHomographyParams {
  width: number;
  height: number;
  scale: number;
  anchorX: number;
  anchorY: number;
  rotateX: number;
  rotateY: number;
  rotateZ: number;
  offsetX?: number;
  offsetY?: number;
}

export interface ProjectedPoint {
  x: number;
  y: number;
  w: number;
}

export function computeEffectiveZoomDurations(
  clip: Pick<ZoomClip, 'startTime' | 'endTime' | 'enterDuration' | 'exitDuration'>,
): EffectiveZoomDurations {
  const duration = Math.max(0, clip.endTime - clip.startTime);
  const maxPhaseDuration = duration * MAX_ZOOM_TRANSITION_RATIO;
  return {
    enterDuration: Math.min(Math.max(0, clip.enterDuration), maxPhaseDuration),
    exitDuration: Math.min(Math.max(0, clip.exitDuration), maxPhaseDuration),
  };
}

export function evaluateZoomEasing(t: number, easing: ZoomEasing): number {
  const u = clamp(t, 0, 1);
  if (u <= 0) {
    return 0;
  }
  if (u >= 1) {
    return 1;
  }

  switch (easing) {
    case 'linear':
      return u;
    case 'cubic':
      return u < 0.5 ? 4 * u * u * u : 1 - Math.pow(-2 * u + 2, 3) / 2;
    case 'spring':
      return rawSpringResponse(u) / SPRING_END_VALUE;
    default: {
      const exhaustive: never = easing;
      return exhaustive;
    }
  }
}

export function evaluateZoomClipProgress(
  clip: Pick<ZoomClip, 'startTime' | 'endTime' | 'enterDuration' | 'exitDuration' | 'easing'>,
  time: number,
): number {
  if (clip.endTime <= clip.startTime || time <= clip.startTime || time >= clip.endTime) {
    return 0;
  }

  const { enterDuration, exitDuration } = computeEffectiveZoomDurations(clip);

  if (enterDuration > 0 && time < clip.startTime + enterDuration) {
    return evaluateZoomEasing((time - clip.startTime) / enterDuration, clip.easing);
  }

  const exitStartTime = clip.endTime - exitDuration;
  if (exitDuration > 0 && time > exitStartTime) {
    return 1 - evaluateZoomEasing((time - exitStartTime) / exitDuration, clip.easing);
  }

  return 1;
}

export function evaluateZoomState(
  zooms: readonly ZoomClip[],
  time: number,
  pointerFocus?: NormalizedPoint | null,
): EvaluatedZoomState {
  let activeClip: ZoomClip | null = null;
  let bestProgress = 0;

  for (const clip of zooms) {
    if (time <= clip.startTime || time >= clip.endTime) {
      continue;
    }
    const progress = evaluateZoomClipProgress(clip, time);
    if (progress > bestProgress) {
      bestProgress = progress;
      activeClip = clip;
    }
  }

  if (activeClip === null || bestProgress <= 0) {
    return {
      scale: 1,
      focus: { x: 0.5, y: 0.5 },
      activeClip: null,
      progress: 0,
    };
  }

  const focus =
    activeClip.mode === 'auto' && pointerFocus != null
      ? { x: clamp(pointerFocus.x, 0, 1), y: clamp(pointerFocus.y, 0, 1) }
      : { x: activeClip.focus.x, y: activeClip.focus.y };

  return {
    scale: 1 + (activeClip.scale - 1) * bestProgress,
    focus,
    activeClip,
    progress: bestProgress,
  };
}

export function getMotion3DMaxAngle(intensity?: Motion3DIntensity): number {
  return MOTION_3D_INTENSITY_MAX_DEG[intensity ?? 'default'];
}

export function computeMotion3DTargetAngles(
  clip: Pick<
    ZoomClip,
    'motionType' | 'intensity' | 'tiltPreset' | 'rotateX' | 'rotateY' | 'rotateZ'
  >,
  focus: NormalizedPoint,
): EulerAngles3D {
  if ((clip.motionType ?? '2d') !== '3d') {
    return { rotateX: 0, rotateY: 0, rotateZ: 0 };
  }

  const maxDeg = getMotion3DMaxAngle(clip.intensity);
  const preset: Motion3DTiltPreset = clip.tiltPreset ?? 'auto';

  switch (preset) {
    case 'auto': {
      const dx = clamp(focus.x - 0.5, -0.5, 0.5) * 2;
      const dy = clamp(focus.y - 0.5, -0.5, 0.5) * 2;
      return {
        rotateX: dy * maxDeg * TILT_AUTO_RX_SLOPE + maxDeg * TILT_AUTO_RX_BIAS * (1 - Math.abs(dy)),
        rotateY:
          -dx * maxDeg * TILT_AUTO_RY_SLOPE + maxDeg * TILT_AUTO_RY_BIAS * (1 - Math.abs(dx)),
        rotateZ: -dx * dy * maxDeg * TILT_AUTO_RZ_SLOPE,
      };
    }
    case 'left':
      return {
        rotateX: maxDeg * TILT_AUTO_RX_BIAS,
        rotateY: maxDeg * TILT_AUTO_RY_SLOPE,
        rotateZ: 0,
      };
    case 'right':
      return {
        rotateX: maxDeg * TILT_AUTO_RX_BIAS,
        rotateY: -maxDeg * TILT_AUTO_RY_SLOPE,
        rotateZ: 0,
      };
    case 'top':
      return {
        rotateX: -maxDeg * TILT_AUTO_RX_SLOPE,
        rotateY: 0,
        rotateZ: 0,
      };
    case 'bottom':
      return {
        rotateX: maxDeg * TILT_AUTO_RX_SLOPE,
        rotateY: 0,
        rotateZ: 0,
      };
    case 'custom':
      return {
        rotateX: clamp(clip.rotateX ?? 0, -MAX_CUSTOM_ROTATE_X_DEG, MAX_CUSTOM_ROTATE_X_DEG),
        rotateY: clamp(clip.rotateY ?? 0, -MAX_CUSTOM_ROTATE_Y_DEG, MAX_CUSTOM_ROTATE_Y_DEG),
        rotateZ: clamp(clip.rotateZ ?? 0, -MAX_CUSTOM_ROTATE_Z_DEG, MAX_CUSTOM_ROTATE_Z_DEG),
      };
    default: {
      const exhaustive: never = preset;
      return exhaustive;
    }
  }
}

export function evaluateZoomMotionState(
  zooms: readonly ZoomClip[],
  time: number,
  pointerFocus?: NormalizedPoint | null,
): EvaluatedZoomMotionState {
  const base = evaluateZoomState(zooms, time, pointerFocus);
  const clip = base.activeClip;

  if (clip === null || base.progress <= 0) {
    return {
      ...base,
      motionType: '2d',
      rotateX: 0,
      rotateY: 0,
      rotateZ: 0,
      offsetX: 0,
      offsetY: 0,
    };
  }

  const clampedTargetScale = clamp(clip.scale, MIN_ZOOM_SCALE, MAX_ZOOM_SCALE);
  const scale = 1 + (clampedTargetScale - 1) * base.progress;
  const motionType: ZoomMotionType = clip.motionType ?? '2d';
  const targetAngles = computeMotion3DTargetAngles(clip, base.focus);
  const targetOffsetX =
    motionType === '3d' && clip.mode === 'fixed'
      ? clamp(clip.offsetX ?? 0, -MAX_MANUAL_OFFSET, MAX_MANUAL_OFFSET)
      : 0;
  const targetOffsetY =
    motionType === '3d' && clip.mode === 'fixed'
      ? clamp(clip.offsetY ?? 0, -MAX_MANUAL_OFFSET, MAX_MANUAL_OFFSET)
      : 0;

  return {
    scale,
    focus: base.focus,
    activeClip: clip,
    progress: base.progress,
    motionType,
    rotateX: targetAngles.rotateX * base.progress,
    rotateY: targetAngles.rotateY * base.progress,
    rotateZ: targetAngles.rotateZ * base.progress,
    offsetX: targetOffsetX * base.progress,
    offsetY: targetOffsetY * base.progress,
  };
}

/**
 * Computes the forward 3x3 perspective homography `H` mapping card-local pixels `(px, py, 1)`
 * to output canvas homogeneous coordinates `(ox * w, oy * w, w)`.
 * Rotation order: `R = Rz(rotateZ) * Ry(rotateY) * Rx(rotateX)`.
 * Focal length: `f = 1.65 * max(width, height)`.
 */
export function computeCardHomography(params: CardHomographyParams): Mat3 {
  const { width, height, scale, anchorX, anchorY } = params;
  const offsetX = params.offsetX ?? 0;
  const offsetY = params.offsetY ?? 0;
  const rx = params.rotateX * DEG_TO_RAD;
  const ry = params.rotateY * DEG_TO_RAD;
  const rz = params.rotateZ * DEG_TO_RAD;

  const cxRot = Math.cos(rx);
  const sxRot = Math.sin(rx);
  const cyRot = Math.cos(ry);
  const syRot = Math.sin(ry);
  const czRot = Math.cos(rz);
  const szRot = Math.sin(rz);

  // First two columns of R = Rz(rz) * Ry(ry) * Rx(rx) acting on the z = 0 card plane.
  const r00 = czRot * cyRot;
  const r10 = szRot * cyRot;
  const r20 = -syRot;

  const r01 = czRot * syRot * sxRot - szRot * cxRot;
  const r11 = szRot * syRot * sxRot + czRot * cxRot;
  const r21 = cyRot * sxRot;

  const f = PERSPECTIVE_FOCAL_FACTOR * Math.max(1, Math.max(width, height));
  const c0 = -anchorX * scale + offsetX * width;
  const c1 = -anchorY * scale + offsetY * height;
  const cx = width * 0.5;
  const cy = height * 0.5;

  const h20 = -(r20 * scale) / f;
  const h21 = -(r21 * scale) / f;
  const h22 = 1 - (r20 * c0 + r21 * c1) / f;

  const h00 = r00 * scale + cx * h20;
  const h01 = r01 * scale + cx * h21;
  const h02 = r00 * c0 + r01 * c1 + cx * h22;

  const h10 = r10 * scale + cy * h20;
  const h11 = r11 * scale + cy * h21;
  const h12 = r10 * c0 + r11 * c1 + cy * h22;

  return [
    normalizeZero(h00),
    normalizeZero(h01),
    normalizeZero(h02),
    normalizeZero(h10),
    normalizeZero(h11),
    normalizeZero(h12),
    normalizeZero(h20),
    normalizeZero(h21),
    normalizeZero(h22),
  ];
}

export function invertMat3(m: Mat3): Mat3 | null {
  const [m00, m01, m02, m10, m11, m12, m20, m21, m22] = m;

  const a00 = m11 * m22 - m12 * m21;
  const a01 = -(m01 * m22 - m02 * m21);
  const a02 = m01 * m12 - m02 * m11;

  const a10 = -(m10 * m22 - m12 * m20);
  const a11 = m00 * m22 - m02 * m20;
  const a12 = -(m00 * m12 - m02 * m10);

  const a20 = m10 * m21 - m11 * m20;
  const a21 = -(m00 * m21 - m01 * m20);
  const a22 = m00 * m11 - m01 * m10;

  const det = m00 * a00 + m01 * a10 + m02 * a20;
  if (!Number.isFinite(det) || Math.abs(det) <= DETERMINANT_EPSILON) {
    return null;
  }

  const invDet = 1 / det;
  return [
    normalizeZero(a00 * invDet),
    normalizeZero(a01 * invDet),
    normalizeZero(a02 * invDet),
    normalizeZero(a10 * invDet),
    normalizeZero(a11 * invDet),
    normalizeZero(a12 * invDet),
    normalizeZero(a20 * invDet),
    normalizeZero(a21 * invDet),
    normalizeZero(a22 * invDet),
  ];
}

/**
 * Computes the analytic 3x3 inverse homography `H^-1` mapping output canvas pixels `(ox, oy, 1)`
 * back to card-local homogeneous coordinates `(px * w, py * w, w)`.
 * Falls back safely to a 2D affine inverse (or identity) if the determinant is near zero.
 */
export function computeCardHomographyInverse(params: CardHomographyParams): Mat3 {
  const forward = computeCardHomography(params);
  const inverse = invertMat3(forward);
  if (inverse !== null) {
    return inverse;
  }

  const safeScale =
    Number.isFinite(params.scale) && Math.abs(params.scale) > 1e-6 ? params.scale : 1;
  const fallback = computeCardHomography({
    width: Number.isFinite(params.width) && params.width > 0 ? params.width : 1,
    height: Number.isFinite(params.height) && params.height > 0 ? params.height : 1,
    scale: safeScale,
    anchorX: Number.isFinite(params.anchorX) ? params.anchorX : 0,
    anchorY: Number.isFinite(params.anchorY) ? params.anchorY : 0,
    rotateX: 0,
    rotateY: 0,
    rotateZ: 0,
    offsetX: Number.isFinite(params.offsetX) ? params.offsetX : 0,
    offsetY: Number.isFinite(params.offsetY) ? params.offsetY : 0,
  });
  return invertMat3(fallback) ?? [1, 0, 0, 0, 1, 0, 0, 0, 1];
}

export function projectPointByHomography(h: Mat3, x: number, y: number): ProjectedPoint {
  const w = h[6] * x + h[7] * y + h[8];
  const safeW = Math.abs(w) > DETERMINANT_EPSILON ? w : 1;
  return {
    x: (h[0] * x + h[1] * y + h[2]) / safeW,
    y: (h[3] * x + h[4] * y + h[5]) / safeW,
    w,
  };
}

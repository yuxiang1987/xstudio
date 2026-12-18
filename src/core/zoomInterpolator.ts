// Pure zoom enter/exit transition interpolator with zero DOM dependencies.

import type { NormalizedPoint, ZoomClip, ZoomEasing } from './types';

export const MAX_ZOOM_TRANSITION_RATIO = 0.45;

const SPRING_DAMPING_RATIO = 0.96;
const SPRING_OMEGA = 10;
const SPRING_OMEGA_D = SPRING_OMEGA * Math.sqrt(1 - SPRING_DAMPING_RATIO * SPRING_DAMPING_RATIO);

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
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

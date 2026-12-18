// Pure pointer trajectory reconstruction and 240Hz zero-phase bidirectional spring engine.
// Zero DOM dependencies. Aligns with docs/TDD.md section 7.2 (P1-T3 core scope).

import { BoundedLruCache } from './lruCache';
import type { TimelineMap, TimelineSegment } from './timelineOps';
import type {
  CursorConfig,
  CursorKind,
  NormalizedPoint,
  PointerEventRecord,
  PointerTrackFile,
} from './types';

export const MAXIMUM_CONTINUOUS_INPUT_GAP = 0.12;
export const MAXIMUM_SLOW_MOVE_GAP = 0.5;
export const MAXIMUM_SLOW_MOVE_DISTANCE = 0.03;
export const POINTER_SAMPLE_RATE_HZ = 240;
export const CLICK_ANCHOR_HALF_WINDOW = 0.18;
export const CUT_BRIDGE_HALF_WINDOW = 0.09;
export const CLICK_RIPPLE_DURATION = 0.42;
export const SMOOTHNESS_CACHE_CAPACITY = 2;
export const MAX_CURSOR_TILT_RADIANS = (9 * Math.PI) / 180;
export const IDLE_HIDE_DELAY_SEC = 2.0;
export const IDLE_MOVE_DEADZONE = 0.003;
export const IDLE_FADE_OUT_SEC = 0.2;
export const IDLE_FADE_IN_SEC = 0.12;

const MAX_SPRING_INTEGRATION_DT = 0.05;
const TIMESTAMP_EPSILON = 1e-9;
const PRESSED_SCALE = 0.86;
const PRESS_DOWN_DURATION_SEC = 0.06;
const PRESS_UP_DURATION_SEC = 0.14;
const TILT_SHORT_WINDOW_SEC = 0.08;
const TILT_LONG_WINDOW_SEC = 0.16;
const TILT_CROSS_GAIN = 0.12;
const SEGMENT_PRESS_CACHE_CAPACITY = 16;
const DEFAULT_POINT: NormalizedPoint = { x: 0.5, y: 0.5 };

type PointerEvalConfig = Pick<
  CursorConfig,
  'smoothness' | 'style' | 'clickRipple' | 'autoHideIdle'
>;

export interface SpringParams {
  quantized: number;
  mass: number;
  stiffness: number;
  damping: number;
}

export interface PointerEvaluation {
  time: number;
  position: NormalizedPoint;
  rawPosition: NormalizedPoint;
  inBounds: boolean;
  cursorKind: CursorKind;
  opacity: number;
  rotationRadians: number;
  pressScale: number;
  clickPhase: number | null;
  isPressed: boolean;
}

interface RawSample {
  position: NormalizedPoint;
  inBounds: boolean;
  cursorKind: CursorKind;
}

interface ClickAnchor {
  time: number;
  location: NormalizedPoint;
  gridIndex: number;
}

interface BakedPointerTrack {
  times: Float64Array;
  xs: Float64Array;
  ys: Float64Array;
}

interface IdleFadeSegment {
  startTime: number;
  startOpacity: number;
  targetOpacity: number;
  duration: number;
}

interface PressMotionSegment {
  startTime: number;
  startScale: number;
  targetScale: number;
  duration: number;
  isPressed: boolean;
}

function easeOutCubic(u: number): number {
  const t = clamp(u, 0, 1);
  return 1 - Math.pow(1 - t, 3);
}

function isButtonEvent(event: PointerEventRecord): boolean {
  return (
    event.kind === 'leftClick' ||
    event.kind === 'rightClick' ||
    event.kind === 'leftUp' ||
    event.kind === 'rightUp'
  );
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

function isClickEvent(event: PointerEventRecord): boolean {
  return event.kind === 'leftClick' || event.kind === 'rightClick';
}

export function quantizeSmoothness(smoothness: number): number {
  return Math.round(clamp(smoothness, 0, 1) * 20) / 20;
}

export function deriveSpringParams(smoothness: number): SpringParams {
  const quantized = quantizeSmoothness(smoothness);
  const mass = 1.0;
  const stiffness = 1200 - quantized * 1040;
  const damping = 2 * Math.sqrt(mass * stiffness) * 0.98;
  return { quantized, mass, stiffness, damping };
}

export function quinticSmootherStep(u: number): number {
  const t = clamp(u, 0, 1);
  return t * t * t * (t * (t * 6 - 15) + 10);
}

function findFirstEventIndexAtOrAfter(events: readonly PointerEventRecord[], time: number): number {
  let low = 0;
  let high = events.length - 1;
  let answer = events.length;
  while (low <= high) {
    const mid = (low + high) >>> 1;
    if (events[mid].time >= time) {
      answer = mid;
      high = mid - 1;
    } else {
      low = mid + 1;
    }
  }
  return answer;
}

function findSegmentIndexAtOutput(
  segments: readonly TimelineSegment[],
  outputTime: number,
): number {
  const count = segments.length;
  if (count === 0) {
    return -1;
  }
  const clamped = clamp(outputTime, segments[0].outputStart, segments[count - 1].outputEnd);
  let low = 0;
  let high = count - 1;
  while (low <= high) {
    const mid = (low + high) >>> 1;
    const seg = segments[mid];
    if (clamped < seg.outputStart) {
      high = mid - 1;
    } else if (clamped >= seg.outputEnd && mid < count - 1) {
      low = mid + 1;
    } else {
      return mid;
    }
  }
  return count - 1;
}

function isDiscontinuousCut(prev: TimelineSegment, next: TimelineSegment): boolean {
  return Math.abs(next.sourceStart - prev.sourceEnd) > TIMESTAMP_EPSILON;
}

function computeCutBridgeHalfWindow(
  segments: readonly TimelineSegment[],
  leftIdx: number,
  rightIdx: number,
): number {
  const prev = segments[leftIdx];
  const next = segments[rightIdx];
  const prevHasLeftCut = leftIdx > 0 && isDiscontinuousCut(segments[leftIdx - 1], prev);
  const nextHasRightCut =
    rightIdx + 1 < segments.length && isDiscontinuousCut(next, segments[rightIdx + 1]);
  const prevAvailable = prevHasLeftCut ? prev.duration * 0.5 : prev.duration;
  const nextAvailable = nextHasRightCut ? next.duration * 0.5 : next.duration;
  return Math.min(CUT_BRIDGE_HALF_WINDOW, prevAvailable, nextAvailable);
}

function findLastEventIndexAtOrBefore(events: readonly PointerEventRecord[], time: number): number {
  let low = 0;
  let high = events.length - 1;
  let answer = -1;
  while (low <= high) {
    const mid = (low + high) >>> 1;
    if (events[mid].time <= time) {
      answer = mid;
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }
  return answer;
}

function findLastTimeIndexAtOrBefore(times: Float64Array, time: number): number {
  let low = 0;
  let high = times.length - 1;
  let answer = -1;
  while (low <= high) {
    const mid = (low + high) >>> 1;
    if (times[mid] <= time) {
      answer = mid;
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }
  return answer;
}

function forwardSpringPass(
  times: Float64Array,
  target: Float64Array,
  params: SpringParams,
): Float64Array {
  const n = times.length;
  const output = new Float64Array(n);
  if (n === 0) {
    return output;
  }

  let pos = target[0];
  let vel = 0;
  output[0] = pos;

  for (let i = 1; i < n; i += 1) {
    const dt = Math.min(Math.max(0, times[i] - times[i - 1]), MAX_SPRING_INTEGRATION_DT);
    if (dt > 0) {
      const acc = (params.stiffness * (target[i] - pos) - params.damping * vel) / params.mass;
      vel += acc * dt;
      pos += vel * dt;
    }
    output[i] = pos;
  }

  return output;
}

function reverseSpringPass(
  times: Float64Array,
  forward: Float64Array,
  params: SpringParams,
): Float64Array {
  const n = times.length;
  const output = new Float64Array(n);
  if (n === 0) {
    return output;
  }

  let pos = forward[n - 1];
  let vel = 0;
  output[n - 1] = pos;

  for (let i = n - 2; i >= 0; i -= 1) {
    const dt = Math.min(Math.max(0, times[i + 1] - times[i]), MAX_SPRING_INTEGRATION_DT);
    if (dt > 0) {
      const acc = (params.stiffness * (forward[i] - pos) - params.damping * vel) / params.mass;
      vel += acc * dt;
      pos += vel * dt;
    }
    output[i] = pos;
  }

  return output;
}

export class PointerTrackEngine {
  private readonly events: PointerEventRecord[];
  private readonly clicks: PointerEventRecord[];
  private readonly buttonEvents: PointerEventRecord[];
  private readonly cache = new BoundedLruCache<number, BakedPointerTrack>(
    SMOOTHNESS_CACHE_CAPACITY,
  );
  private readonly segmentPressCache = new BoundedLruCache<string, PressMotionSegment[]>(
    SEGMENT_PRESS_CACHE_CAPACITY,
  );
  private idleSegments: IdleFadeSegment[] | null = null;
  private pressSegments: PressMotionSegment[] | null = null;
  private totalBakes = 0;

  constructor(trackFile: Readonly<PointerTrackFile>) {
    this.events = [...trackFile.events].sort((a, b) => a.time - b.time);

    // Deduplicate clicks sharing the exact same timestamp, keeping the latest event.
    const deduplicatedClicks: PointerEventRecord[] = [];
    const buttons: PointerEventRecord[] = [];
    for (const event of this.events) {
      if (isButtonEvent(event)) {
        buttons.push(event);
      }
      if (!isClickEvent(event)) {
        continue;
      }
      const prev = deduplicatedClicks[deduplicatedClicks.length - 1];
      if (prev && Math.abs(event.time - prev.time) <= TIMESTAMP_EPSILON) {
        deduplicatedClicks[deduplicatedClicks.length - 1] = event;
      } else {
        deduplicatedClicks.push(event);
      }
    }
    this.clicks = deduplicatedClicks;
    this.buttonEvents = buttons;
  }

  get cacheSize(): number {
    return this.cache.size;
  }

  get bakeCount(): number {
    return this.totalBakes;
  }

  sampleRaw(time: number): RawSample {
    const count = this.events.length;
    if (count === 0) {
      return { position: { ...DEFAULT_POINT }, inBounds: false, cursorKind: 'arrow' };
    }

    if (time <= this.events[0].time) {
      const first = this.events[0];
      return {
        position: { x: first.location.x, y: first.location.y },
        inBounds: first.inBounds,
        cursorKind: first.cursorKind ?? 'arrow',
      };
    }

    if (time >= this.events[count - 1].time) {
      const last = this.events[count - 1];
      return {
        position: { x: last.location.x, y: last.location.y },
        inBounds: last.inBounds,
        cursorKind: last.cursorKind ?? 'arrow',
      };
    }

    const lowerIndex = findLastEventIndexAtOrBefore(this.events, time);
    const lower = this.events[lowerIndex];
    const upper = this.events[lowerIndex + 1];

    if (time === lower.time) {
      return {
        position: { x: lower.location.x, y: lower.location.y },
        inBounds: lower.inBounds,
        cursorKind: lower.cursorKind ?? 'arrow',
      };
    }

    if (time === upper.time) {
      return {
        position: { x: upper.location.x, y: upper.location.y },
        inBounds: upper.inBounds,
        cursorKind: upper.cursorKind ?? 'arrow',
      };
    }

    const gap = upper.time - lower.time;
    const dx = upper.location.x - lower.location.x;
    const dy = upper.location.y - lower.location.y;
    const distance = Math.hypot(dx, dy);

    const isContinuous =
      gap <= MAXIMUM_CONTINUOUS_INPUT_GAP ||
      (gap <= MAXIMUM_SLOW_MOVE_GAP && distance <= MAXIMUM_SLOW_MOVE_DISTANCE);

    if (!isContinuous) {
      return {
        position: { x: lower.location.x, y: lower.location.y },
        inBounds: lower.inBounds,
        cursorKind: lower.cursorKind ?? 'arrow',
      };
    }

    const alpha = gap > 0 ? (time - lower.time) / gap : 0;
    return {
      position: {
        x: lower.location.x + dx * alpha,
        y: lower.location.y + dy * alpha,
      },
      inBounds: lower.inBounds,
      cursorKind: lower.cursorKind ?? 'arrow',
    };
  }

  evaluate(
    time: number,
    config: PointerEvalConfig,
  ): PointerEvaluation {
    return this.evaluateCore(time, config);
  }

  evaluateAtOutput(
    outputTime: number,
    timelineMap: TimelineMap,
    config: PointerEvalConfig,
  ): PointerEvaluation {
    const segments = timelineMap.segments;
    const segIdx = findSegmentIndexAtOutput(segments, outputTime);
    if (segIdx < 0) {
      return this.evaluateCore(0, config);
    }

    const segment = segments[segIdx];
    const clampedOutput = clamp(outputTime, segment.outputStart, segment.outputEnd);
    const sourceTime = clamp(
      segment.sourceStart + (clampedOutput - segment.outputStart),
      segment.sourceStart,
      segment.sourceEnd,
    );
    return this.evaluateCore(
      sourceTime,
      config,
      segment.sourceStart,
      segment.sourceEnd,
      segments,
      segIdx,
      clampedOutput,
    );
  }

  private evaluateCore(
    time: number,
    config: PointerEvalConfig,
    minSourceTime?: number,
    maxSourceTime?: number,
    segments?: readonly TimelineSegment[],
    segIdx?: number,
    clampedOutput?: number,
  ): PointerEvaluation {
    const raw = this.sampleRaw(time);

    if (this.events.length === 0) {
      return {
        time,
        position: { ...DEFAULT_POINT },
        rawPosition: raw.position,
        inBounds: false,
        cursorKind: 'arrow',
        opacity: config.style === 'hidden' ? 0 : 1,
        rotationRadians: 0,
        pressScale: 1,
        clickPhase: null,
        isPressed: false,
      };
    }

    const baked = this.getOrBakeTrack(config.smoothness);
    const basePosition = this.sampleBaked(baked, time);
    const position =
      segments !== undefined && segIdx !== undefined && clampedOutput !== undefined
        ? this.resolveCutBridgedPosition(baked, segments, segIdx, clampedOutput, basePosition)
        : basePosition;
    const { isPressed, pressScale } = this.evaluatePressMotion(time, minSourceTime, maxSourceTime);
    const clickPhase = config.clickRipple
      ? this.evaluateClickPhase(time, minSourceTime, maxSourceTime)
      : null;
    const rotationRadians = this.evaluateRotationRadians(baked, time, position);
    const opacity =
      config.style === 'hidden' ? 0 : config.autoHideIdle ? this.evaluateIdleOpacity(time) : 1;

    return {
      time,
      position,
      rawPosition: raw.position,
      inBounds: raw.inBounds,
      cursorKind: raw.cursorKind,
      opacity,
      rotationRadians,
      pressScale,
      clickPhase,
      isPressed,
    };
  }

  private resolveCutBridgedPosition(
    baked: BakedPointerTrack,
    segments: readonly TimelineSegment[],
    segIdx: number,
    clampedOutput: number,
    basePosition: NormalizedPoint,
  ): NormalizedPoint {
    const curr = segments[segIdx];
    let chosenLeftIdx = -1;
    let chosenRightIdx = -1;
    let chosenCutTime = 0;
    let chosenHalfWindow = 0;
    let chosenDistance = Infinity;

    if (segIdx > 0) {
      const prev = segments[segIdx - 1];
      if (isDiscontinuousCut(prev, curr)) {
        const cutTime = prev.outputEnd;
        const halfWindow = computeCutBridgeHalfWindow(segments, segIdx - 1, segIdx);
        const distance = Math.abs(clampedOutput - cutTime);
        if (halfWindow > TIMESTAMP_EPSILON && distance <= halfWindow + TIMESTAMP_EPSILON) {
          chosenLeftIdx = segIdx - 1;
          chosenRightIdx = segIdx;
          chosenCutTime = cutTime;
          chosenHalfWindow = halfWindow;
          chosenDistance = distance;
        }
      }
    }

    if (segIdx + 1 < segments.length) {
      const next = segments[segIdx + 1];
      if (isDiscontinuousCut(curr, next)) {
        const cutTime = curr.outputEnd;
        const halfWindow = computeCutBridgeHalfWindow(segments, segIdx, segIdx + 1);
        const distance = Math.abs(clampedOutput - cutTime);
        if (
          halfWindow > TIMESTAMP_EPSILON &&
          distance <= halfWindow + TIMESTAMP_EPSILON &&
          distance < chosenDistance
        ) {
          chosenLeftIdx = segIdx;
          chosenRightIdx = segIdx + 1;
          chosenCutTime = cutTime;
          chosenHalfWindow = halfWindow;
        }
      }
    }

    if (chosenLeftIdx < 0) {
      return basePosition;
    }

    const pPrev = this.sampleBaked(baked, segments[chosenLeftIdx].sourceEnd);
    const pNext = this.sampleBaked(baked, segments[chosenRightIdx].sourceStart);
    const u = (clampedOutput - (chosenCutTime - chosenHalfWindow)) / (chosenHalfWindow * 2);
    const weight = quinticSmootherStep(u);
    return {
      x: pPrev.x + (pNext.x - pPrev.x) * weight,
      y: pPrev.y + (pNext.y - pPrev.y) * weight,
    };
  }

  private getOrBakeTrack(smoothness: number): BakedPointerTrack {
    const params = deriveSpringParams(smoothness);
    const cached = this.cache.get(params.quantized);
    if (cached !== undefined) {
      return cached;
    }

    const baked = this.bakeTrack(params);
    this.cache.set(params.quantized, baked);
    this.totalBakes += 1;
    return baked;
  }

  private bakeTrack(params: SpringParams): BakedPointerTrack {
    const startTime = this.events[0].time;
    const endTime = this.events[this.events.length - 1].time;
    const step = 1 / POINTER_SAMPLE_RATE_HZ;
    const gridCount = endTime > startTime ? Math.floor((endTime - startTime) * POINTER_SAMPLE_RATE_HZ) + 1 : 1;

    // Single-pass merge of uniform 240Hz grid timestamps and exact click timestamps.
    const mergedTimes: number[] = [];
    const clickAnchors: ClickAnchor[] = [];
    let gridIndex = 0;
    let clickIndex = 0;

    const pushTime = (t: number, clickEvent: PointerEventRecord | null): void => {
      const lastIdx = mergedTimes.length - 1;
      if (lastIdx >= 0 && Math.abs(t - mergedTimes[lastIdx]) <= TIMESTAMP_EPSILON) {
        if (clickEvent !== null) {
          mergedTimes[lastIdx] = clickEvent.time;
          clickAnchors.push({
            time: clickEvent.time,
            location: clickEvent.location,
            gridIndex: lastIdx,
          });
        }
        return;
      }
      const nextIdx = mergedTimes.length;
      mergedTimes.push(t);
      if (clickEvent !== null) {
        clickAnchors.push({
          time: clickEvent.time,
          location: clickEvent.location,
          gridIndex: nextIdx,
        });
      }
    };

    while (gridIndex < gridCount || clickIndex < this.clicks.length) {
      const gridTime = gridIndex < gridCount ? startTime + gridIndex * step : Infinity;
      const clickEvent = clickIndex < this.clicks.length ? this.clicks[clickIndex] : null;
      const clickTime = clickEvent !== null ? clickEvent.time : Infinity;

      if (Math.abs(gridTime - clickTime) <= TIMESTAMP_EPSILON && clickEvent !== null) {
        pushTime(clickEvent.time, clickEvent);
        gridIndex += 1;
        clickIndex += 1;
      } else if (clickTime < gridTime && clickEvent !== null) {
        pushTime(clickEvent.time, clickEvent);
        clickIndex += 1;
      } else {
        pushTime(gridTime, null);
        gridIndex += 1;
      }
    }

    if (mergedTimes.length === 0 || endTime - mergedTimes[mergedTimes.length - 1] > TIMESTAMP_EPSILON) {
      pushTime(endTime, null);
    }

    const n = mergedTimes.length;
    const times = Float64Array.from(mergedTimes);
    const rawXs = new Float64Array(n);
    const rawYs = new Float64Array(n);

    for (let i = 0; i < n; i += 1) {
      const sample = this.sampleRaw(times[i]);
      rawXs[i] = sample.position.x;
      rawYs[i] = sample.position.y;
    }

    const forwardXs = forwardSpringPass(times, rawXs, params);
    const forwardYs = forwardSpringPass(times, rawYs, params);
    const smoothXs = reverseSpringPass(times, forwardXs, params);
    const smoothYs = reverseSpringPass(times, forwardYs, params);

    // Distribute click residual corrections within [t - 0.18, t + 0.18] truncated by neighbor midpoints.
    for (let c = 0; c < clickAnchors.length; c += 1) {
      const anchor = clickAnchors[c];
      const tc = anchor.time;
      const idx = anchor.gridIndex;
      const residualX = anchor.location.x - smoothXs[idx];
      const residualY = anchor.location.y - smoothYs[idx];

      const leftBound =
        c > 0
          ? Math.max(tc - CLICK_ANCHOR_HALF_WINDOW, (clickAnchors[c - 1].time + tc) * 0.5)
          : tc - CLICK_ANCHOR_HALF_WINDOW;
      const rightBound =
        c + 1 < clickAnchors.length
          ? Math.min(tc + CLICK_ANCHOR_HALF_WINDOW, (tc + clickAnchors[c + 1].time) * 0.5)
          : tc + CLICK_ANCHOR_HALF_WINDOW;

      const leftSpan = tc - leftBound;
      if (leftSpan > 0) {
        for (let j = idx - 1; j >= 0 && times[j] > leftBound; j -= 1) {
          const weight = quinticSmootherStep((times[j] - leftBound) / leftSpan);
          smoothXs[j] += residualX * weight;
          smoothYs[j] += residualY * weight;
        }
      }

      const rightSpan = rightBound - tc;
      if (rightSpan > 0) {
        for (let j = idx + 1; j < n && times[j] < rightBound; j += 1) {
          const weight = quinticSmootherStep((rightBound - times[j]) / rightSpan);
          smoothXs[j] += residualX * weight;
          smoothYs[j] += residualY * weight;
        }
      }

      // Assign exact click coordinates directly on the click sample so residual is strictly 0.0.
      smoothXs[idx] = anchor.location.x;
      smoothYs[idx] = anchor.location.y;
    }

    return { times, xs: smoothXs, ys: smoothYs };
  }

  private sampleBaked(baked: BakedPointerTrack, time: number): NormalizedPoint {
    const n = baked.times.length;
    if (n === 0) {
      return { ...DEFAULT_POINT };
    }
    if (time <= baked.times[0]) {
      return { x: baked.xs[0], y: baked.ys[0] };
    }
    if (time >= baked.times[n - 1]) {
      return { x: baked.xs[n - 1], y: baked.ys[n - 1] };
    }

    const idx = findLastTimeIndexAtOrBefore(baked.times, time);
    if (baked.times[idx] === time) {
      return { x: baked.xs[idx], y: baked.ys[idx] };
    }
    if (idx + 1 < n && baked.times[idx + 1] === time) {
      return { x: baked.xs[idx + 1], y: baked.ys[idx + 1] };
    }

    const t0 = baked.times[idx];
    const t1 = baked.times[idx + 1];
    const alpha = (time - t0) / (t1 - t0);
    return {
      x: baked.xs[idx] + (baked.xs[idx + 1] - baked.xs[idx]) * alpha,
      y: baked.ys[idx] + (baked.ys[idx + 1] - baked.ys[idx]) * alpha,
    };
  }

  private evaluateRotationRadians(
    baked: BakedPointerTrack,
    time: number,
    currentPos: NormalizedPoint,
  ): number {
    if (baked.times.length < 2) {
      return 0;
    }
    const startTime = baked.times[0];
    if (time <= startTime + TIMESTAMP_EPSILON) {
      return 0;
    }

    const tShort = Math.max(startTime, time - TILT_SHORT_WINDOW_SEC);
    const tLong = Math.max(startTime, time - TILT_LONG_WINDOW_SEC);
    const dtShort = time - tShort;
    const dtLong = tShort - tLong;
    if (dtShort <= 1e-6 || dtLong <= 1e-6) {
      return 0;
    }

    const pShort = this.sampleBaked(baked, tShort);
    const pLong = this.sampleBaked(baked, tLong);
    const vxShort = (currentPos.x - pShort.x) / dtShort;
    const vyShort = (currentPos.y - pShort.y) / dtShort;
    const vxLong = (pShort.x - pLong.x) / dtLong;
    const vyLong = (pShort.y - pLong.y) / dtLong;

    const cross = vxLong * vyShort - vyLong * vxShort;
    return Math.tanh(cross * TILT_CROSS_GAIN) * MAX_CURSOR_TILT_RADIANS;
  }

  private buildPressSegmentsInRange(startIdx: number, endIdx: number): PressMotionSegment[] {
    if (startIdx > endIdx || startIdx < 0 || endIdx >= this.buttonEvents.length) {
      return [];
    }

    const segments: PressMotionSegment[] = [];
    let leftDown = false;
    let rightDown = false;
    let anyDown = false;
    let segStartTime = this.buttonEvents[startIdx].time;
    let segStartScale = 1;
    let segTargetScale = 1;
    let segDuration = 0;

    const sampleSegment = (t: number): number => {
      if (segDuration <= 0 || t + TIMESTAMP_EPSILON >= segStartTime + segDuration) {
        return segTargetScale;
      }
      const progress = (t - segStartTime) / segDuration;
      return segStartScale + (segTargetScale - segStartScale) * easeOutCubic(progress);
    };

    for (let i = startIdx; i <= endIdx; i += 1) {
      const event = this.buttonEvents[i];
      if (event.kind === 'leftClick') {
        leftDown = true;
      } else if (event.kind === 'rightClick') {
        rightDown = true;
      } else if (event.kind === 'leftUp') {
        leftDown = false;
      } else if (event.kind === 'rightUp') {
        rightDown = false;
      }

      const nextDown = leftDown || rightDown;
      if (nextDown !== anyDown) {
        const currentScale = sampleSegment(event.time);
        anyDown = nextDown;
        segStartTime = event.time;
        segStartScale = currentScale;
        segTargetScale = nextDown ? PRESSED_SCALE : 1;
        segDuration = nextDown ? PRESS_DOWN_DURATION_SEC : PRESS_UP_DURATION_SEC;
        segments.push({
          startTime: segStartTime,
          startScale: segStartScale,
          targetScale: segTargetScale,
          duration: segDuration,
          isPressed: anyDown,
        });
      }
    }

    return segments;
  }

  private getOrBuildPressSegments(): PressMotionSegment[] {
    if (this.pressSegments !== null) {
      return this.pressSegments;
    }
    this.pressSegments = this.buildPressSegmentsInRange(0, this.buttonEvents.length - 1);
    return this.pressSegments;
  }

  private getOrBuildSegmentPressSegments(
    minSourceTime: number,
    maxSourceTime: number,
  ): PressMotionSegment[] {
    if (this.buttonEvents.length === 0) {
      return [];
    }
    const cacheKey = `${minSourceTime}:${maxSourceTime}`;
    const cached = this.segmentPressCache.get(cacheKey);
    if (cached !== undefined) {
      return cached;
    }
    const startIdx = findFirstEventIndexAtOrAfter(
      this.buttonEvents,
      minSourceTime - TIMESTAMP_EPSILON,
    );
    const endIdx = findLastEventIndexAtOrBefore(
      this.buttonEvents,
      maxSourceTime + TIMESTAMP_EPSILON,
    );
    const segments = this.buildPressSegmentsInRange(startIdx, endIdx);
    this.segmentPressCache.set(cacheKey, segments);
    return segments;
  }

  private evaluatePressMotion(
    time: number,
    minSourceTime?: number,
    maxSourceTime?: number,
  ): { isPressed: boolean; pressScale: number } {
    const segments =
      minSourceTime !== undefined && maxSourceTime !== undefined
        ? this.getOrBuildSegmentPressSegments(minSourceTime, maxSourceTime)
        : this.getOrBuildPressSegments();
    if (segments.length === 0 || time < segments[0].startTime) {
      return { isPressed: false, pressScale: 1 };
    }

    let low = 0;
    let high = segments.length - 1;
    let answer = 0;
    while (low <= high) {
      const mid = (low + high) >>> 1;
      if (segments[mid].startTime <= time) {
        answer = mid;
        low = mid + 1;
      } else {
        high = mid - 1;
      }
    }

    const seg = segments[answer];
    if (seg.duration <= 0 || time + TIMESTAMP_EPSILON >= seg.startTime + seg.duration) {
      return { isPressed: seg.isPressed, pressScale: seg.targetScale };
    }
    const progress = (time - seg.startTime) / seg.duration;
    return {
      isPressed: seg.isPressed,
      pressScale: seg.startScale + (seg.targetScale - seg.startScale) * easeOutCubic(progress),
    };
  }

  private getOrBuildIdleSegments(): IdleFadeSegment[] {
    if (this.idleSegments !== null) {
      return this.idleSegments;
    }

    const n = this.events.length;
    if (n === 0) {
      this.idleSegments = [];
      return this.idleSegments;
    }

    const firstTime = this.events[0].time;
    const minIdleTime = firstTime + IDLE_HIDE_DELAY_SEC;

    // Prefix sums of step distances arriving at event i (prefixDist[0] = 0) avoid sliding-window drift.
    const prefixDist = new Float64Array(n + 1);
    const isBtn = new Uint8Array(n);
    isBtn[0] = isButtonEvent(this.events[0]) ? 1 : 0;
    for (let i = 1; i < n; i += 1) {
      const prev = this.events[i - 1].location;
      const curr = this.events[i].location;
      prefixDist[i + 1] = prefixDist[i] + Math.hypot(curr.x - prev.x, curr.y - prev.y);
      isBtn[i] = isButtonEvent(this.events[i]) ? 1 : 0;
    }

    // Idle state can only flip at event timestamps or when an event exits the 2.0s lookback window.
    const candidates: number[] = [];
    for (let i = 0; i < n; i += 1) {
      candidates.push(this.events[i].time);
      candidates.push(this.events[i].time + IDLE_HIDE_DELAY_SEC);
    }
    candidates.sort((a, b) => a - b);

    const segments: IdleFadeSegment[] = [];
    let isIdle = false;
    let segStartTime = firstTime;
    let segStartOpacity = 1;
    let segTargetOpacity = 1;
    let segDuration = 0;

    const sampleSeg = (t: number): number => {
      if (segDuration <= 0 || t + TIMESTAMP_EPSILON >= segStartTime + segDuration) {
        return segTargetOpacity;
      }
      const progress = clamp((t - segStartTime) / segDuration, 0, 1);
      return segStartOpacity + (segTargetOpacity - segStartOpacity) * progress;
    };

    let left = 0;
    let right = 0;
    let windowBtnCount = 0;
    let prevCandidate = -Infinity;

    for (let c = 0; c < candidates.length; c += 1) {
      const t = candidates[c];
      if (t - prevCandidate <= TIMESTAMP_EPSILON) {
        continue;
      }
      prevCandidate = t;

      // Include events with time <= t.
      while (right < n && this.events[right].time <= t + TIMESTAMP_EPSILON) {
        windowBtnCount += isBtn[right];
        right += 1;
      }

      // Exclude events with time <= t - IDLE_HIDE_DELAY_SEC (strictly (t - 2.0, t]).
      const windowStart = t - IDLE_HIDE_DELAY_SEC;
      while (left < right && this.events[left].time <= windowStart + TIMESTAMP_EPSILON) {
        windowBtnCount -= isBtn[left];
        left += 1;
      }

      const windowDist = prefixDist[right] - prefixDist[left];

      const nextIdle =
        t >= minIdleTime - TIMESTAMP_EPSILON &&
        windowBtnCount === 0 &&
        windowDist < IDLE_MOVE_DEADZONE - TIMESTAMP_EPSILON;

      if (nextIdle !== isIdle) {
        const currentOpacity = sampleSeg(t);
        isIdle = nextIdle;
        segStartTime = t;
        segStartOpacity = currentOpacity;
        segTargetOpacity = nextIdle ? 0 : 1;
        segDuration = nextIdle ? IDLE_FADE_OUT_SEC : IDLE_FADE_IN_SEC;
        segments.push({
          startTime: segStartTime,
          startOpacity: segStartOpacity,
          targetOpacity: segTargetOpacity,
          duration: segDuration,
        });
      }
    }

    this.idleSegments = segments;
    return segments;
  }

  private evaluateIdleOpacity(time: number): number {
    const segments = this.getOrBuildIdleSegments();
    if (segments.length === 0 || time < segments[0].startTime) {
      return 1;
    }

    let low = 0;
    let high = segments.length - 1;
    let answer = 0;
    while (low <= high) {
      const mid = (low + high) >>> 1;
      if (segments[mid].startTime <= time) {
        answer = mid;
        low = mid + 1;
      } else {
        high = mid - 1;
      }
    }

    const seg = segments[answer];
    if (seg.duration <= 0 || time + TIMESTAMP_EPSILON >= seg.startTime + seg.duration) {
      return seg.targetOpacity;
    }
    const progress = clamp((time - seg.startTime) / seg.duration, 0, 1);
    return seg.startOpacity + (seg.targetOpacity - seg.startOpacity) * progress;
  }

  private evaluateClickPhase(
    time: number,
    minSourceTime?: number,
    maxSourceTime?: number,
  ): number | null {
    if (this.clicks.length === 0) {
      return null;
    }
    const queryTime = maxSourceTime !== undefined ? Math.min(time, maxSourceTime) : time;
    const idx = findLastEventIndexAtOrBefore(this.clicks, queryTime);
    if (idx < 0) {
      return null;
    }
    const click = this.clicks[idx];
    if (minSourceTime !== undefined && click.time < minSourceTime - TIMESTAMP_EPSILON) {
      return null;
    }
    const elapsed = time - click.time;
    if (elapsed < 0 || elapsed > CLICK_RIPPLE_DURATION) {
      return null;
    }
    return elapsed / CLICK_RIPPLE_DURATION;
  }
}

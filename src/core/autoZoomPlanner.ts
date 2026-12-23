// Pure automatic zoom planner with zero DOM or timelineOps dependencies.
// Aligns with docs/TDD.md section 7.1.

import type {
  NormalizedPoint,
  PointerEventRecord,
  PointerTrackFile,
  TimelineClip,
  ZoomClip,
  ZoomEasing,
  ZoomMotionType,
} from './types';

export interface AutoZoomPlannerOptions {
  zoomScale?: number;
  enterDuration?: number;
  holdDuration?: number;
  exitDuration?: number;
  clickGroupGap?: number;
  safeInset?: number;
  easing?: ZoomEasing;
  motionType?: ZoomMotionType;
}

export const DEFAULT_AUTO_ZOOM_OPTIONS: Required<Omit<AutoZoomPlannerOptions, 'motionType'>> = {
  zoomScale: 1.6,
  enterDuration: 0.7,
  holdDuration: 0.9,
  exitDuration: 0.7,
  clickGroupGap: 1.4,
  safeInset: 0.12,
  easing: 'spring',
};

export const ACTIVITY_TAIL_DURATION = 0.55;
export const MIN_ZOOM_CLIP_DURATION = 0.6;
export const STOP_CLICK_TAIL_WINDOW = 0.3;

const TIMESTAMP_EPSILON = 1e-9;

interface SpatialCluster {
  firstClickTime: number;
  lastClickTime: number;
  minX: number;
  maxX: number;
  minY: number;
  maxY: number;
}

interface ZoomEnvelope {
  startTime: number;
  holdEndTime: number;
  minX: number;
  maxX: number;
  minY: number;
  maxY: number;
}

interface OutputSegment {
  sourceStart: number;
  sourceEnd: number;
  outputStart: number;
  outputEnd: number;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

function isClickEvent(event: PointerEventRecord): boolean {
  return event.kind === 'leftClick' || event.kind === 'rightClick';
}

function computeClampedFocus(
  minX: number,
  maxX: number,
  minY: number,
  maxY: number,
  safeInset: number,
): NormalizedPoint {
  const inset = clamp(safeInset, 0, 0.5);
  return {
    x: clamp((minX + maxX) * 0.5, inset, 1 - inset),
    y: clamp((minY + maxY) * 0.5, inset, 1 - inset),
  };
}

function buildOutputSegments(clips: readonly TimelineClip[]): OutputSegment[] {
  const segments: OutputSegment[] = [];
  let cursor = 0;

  for (const clip of clips) {
    const duration = clip.sourceEnd - clip.sourceStart;
    if (duration <= 0) {
      continue;
    }
    segments.push({
      sourceStart: clip.sourceStart,
      sourceEnd: clip.sourceEnd,
      outputStart: cursor,
      outputEnd: cursor + duration,
    });
    cursor += duration;
  }

  return segments;
}

function findFirstIndexAfter(events: readonly PointerEventRecord[], time: number): number {
  let low = 0;
  let high = events.length;
  while (low < high) {
    const mid = (low + high) >>> 1;
    if (events[mid].time <= time) {
      low = mid + 1;
    } else {
      high = mid;
    }
  }
  return low;
}

export function planAutoZooms(
  pointerTrackFile: Readonly<PointerTrackFile>,
  clips: readonly TimelineClip[],
  options: AutoZoomPlannerOptions = {},
): ZoomClip[] {
  const segments = buildOutputSegments(clips);
  if (segments.length === 0 || pointerTrackFile.events.length === 0) {
    return [];
  }

  const config: Required<Omit<AutoZoomPlannerOptions, 'motionType'>> = {
    ...DEFAULT_AUTO_ZOOM_OPTIONS,
    ...options,
  };
  const motionType: ZoomMotionType = options.motionType ?? '2d';

  const sortedEvents = [...pointerTrackFile.events].sort((a, b) => a.time - b.time);
  const maxSegmentSourceEnd = segments.reduce(
    (max, segment) => Math.max(max, segment.sourceEnd),
    0,
  );
  const lastEventTime = sortedEvents[sortedEvents.length - 1].time;
  const recordingEndTime = Math.max(maxSegmentSourceEnd, lastEventTime);

  let latestRawClick: PointerEventRecord | null = null;
  for (let i = sortedEvents.length - 1; i >= 0; i -= 1) {
    if (isClickEvent(sortedEvents[i])) {
      latestRawClick = sortedEvents[i];
      break;
    }
  }

  // Filter out-of-bounds clicks first; only strip the latest raw click when stopped via islandButton
  // within the trailing STOP_CLICK_TAIL_WINDOW guard of the recording end time.
  const validClicks = sortedEvents.filter((event) => {
    if (!isClickEvent(event) || event.inBounds === false) {
      return false;
    }
    if (
      pointerTrackFile.stopTrigger === 'islandButton' &&
      event === latestRawClick &&
      recordingEndTime - event.time <= STOP_CLICK_TAIL_WINDOW + TIMESTAMP_EPSILON
    ) {
      return false;
    }
    return true;
  });

  if (validClicks.length === 0) {
    return [];
  }

  // Step 1: temporal grouping.
  const temporalGroups: PointerEventRecord[][] = [[validClicks[0]]];
  for (let i = 1; i < validClicks.length; i += 1) {
    const click = validClicks[i];
    const prevClick = validClicks[i - 1];
    if (click.time - prevClick.time <= config.clickGroupGap) {
      temporalGroups[temporalGroups.length - 1].push(click);
    } else {
      temporalGroups.push([click]);
    }
  }

  // Step 2: viewport-adaptive spatial focus clustering within each temporal group.
  const visibleExtent = 1 / Math.max(config.zoomScale, 1);
  const maximumSpanX = visibleExtent * 0.5;
  const maximumSpanY = visibleExtent * 0.7;

  const spatialClusters: SpatialCluster[] = [];
  for (const group of temporalGroups) {
    let current: SpatialCluster = {
      firstClickTime: group[0].time,
      lastClickTime: group[0].time,
      minX: group[0].location.x,
      maxX: group[0].location.x,
      minY: group[0].location.y,
      maxY: group[0].location.y,
    };

    for (let i = 1; i < group.length; i += 1) {
      const click = group[i];
      const nextMinX = Math.min(current.minX, click.location.x);
      const nextMaxX = Math.max(current.maxX, click.location.x);
      const nextMinY = Math.min(current.minY, click.location.y);
      const nextMaxY = Math.max(current.maxY, click.location.y);

      if (nextMaxX - nextMinX <= maximumSpanX && nextMaxY - nextMinY <= maximumSpanY) {
        current.lastClickTime = click.time;
        current.minX = nextMinX;
        current.maxX = nextMaxX;
        current.minY = nextMinY;
        current.maxY = nextMaxY;
      } else {
        spatialClusters.push(current);
        current = {
          firstClickTime: click.time,
          lastClickTime: click.time,
          minX: click.location.x,
          maxX: click.location.x,
          minY: click.location.y,
          maxY: click.location.y,
        };
      }
    }
    spatialClusters.push(current);
  }

  // Step 3: extend hold time across continuous in-bounds pointer movement before the next cluster.
  const inBoundsMoves = sortedEvents.filter(
    (event) => event.inBounds !== false && event.kind === 'move',
  );

  const envelopes: ZoomEnvelope[] = spatialClusters.map((cluster, index) => {
    const nextClusterStart =
      index + 1 < spatialClusters.length ? spatialClusters[index + 1].firstClickTime : Infinity;

    let activityEndTime = cluster.lastClickTime;
    let moveIndex = findFirstIndexAfter(inBoundsMoves, activityEndTime);
    while (moveIndex < inBoundsMoves.length) {
      const move = inBoundsMoves[moveIndex];
      if (move.time >= nextClusterStart) {
        break;
      }
      if (move.time - activityEndTime <= config.clickGroupGap) {
        activityEndTime = move.time;
        moveIndex += 1;
      } else {
        break;
      }
    }

    const baseHoldEnd = cluster.lastClickTime + config.holdDuration;
    const holdEndTime =
      activityEndTime > cluster.lastClickTime
        ? Math.max(baseHoldEnd, activityEndTime + ACTIVITY_TAIL_DURATION)
        : baseHoldEnd;

    return {
      startTime: Math.max(0, cluster.firstClickTime - config.enterDuration),
      holdEndTime,
      minX: cluster.minX,
      maxX: cluster.maxX,
      minY: cluster.minY,
      maxY: cluster.maxY,
    };
  });

  // Step 4: fold adjacent envelopes that cannot complete an exit before the next enters.
  const mergedEnvelopes: ZoomEnvelope[] = [envelopes[0]];
  for (let i = 1; i < envelopes.length; i += 1) {
    const prev = mergedEnvelopes[mergedEnvelopes.length - 1];
    const next = envelopes[i];
    if (prev.holdEndTime + config.exitDuration >= next.startTime) {
      prev.holdEndTime = Math.max(prev.holdEndTime, next.holdEndTime);
      prev.minX = Math.min(prev.minX, next.minX);
      prev.maxX = Math.max(prev.maxX, next.maxX);
      prev.minY = Math.min(prev.minY, next.minY);
      prev.maxY = Math.max(prev.maxY, next.maxY);
    } else {
      mergedEnvelopes.push(next);
    }
  }

  // Step 5: convert to full [startTime, endTime] intervals and clamp independently to each segment.
  const result: ZoomClip[] = [];
  for (const envelope of mergedEnvelopes) {
    const actualExitDuration = config.exitDuration;
    const sourceStart = envelope.startTime;
    const sourceEnd = envelope.holdEndTime + actualExitDuration;
    const focus = computeClampedFocus(
      envelope.minX,
      envelope.maxX,
      envelope.minY,
      envelope.maxY,
      config.safeInset,
    );

    for (const segment of segments) {
      const overlapStart = Math.max(sourceStart, segment.sourceStart);
      const overlapEnd = Math.min(sourceEnd, segment.sourceEnd);
      if (overlapEnd <= overlapStart) {
        continue;
      }

      const outStart = segment.outputStart + (overlapStart - segment.sourceStart);
      const outEnd = segment.outputStart + (overlapEnd - segment.sourceStart);
      if (outEnd - outStart < MIN_ZOOM_CLIP_DURATION) {
        continue;
      }

      result.push({
        id: `auto-zoom-${result.length + 1}`,
        startTime: outStart,
        endTime: outEnd,
        enterDuration: config.enterDuration,
        exitDuration: actualExitDuration,
        scale: config.zoomScale,
        mode: 'auto',
        focus,
        origin: 'automatic',
        easing: config.easing,
        motionType,
        ...(motionType === '3d'
          ? {
              intensity: 'default' as const,
              tiltPreset: 'auto' as const,
              rotateX: 0,
              rotateY: 0,
              rotateZ: 0,
              offsetX: 0,
              offsetY: 0,
            }
          : {}),
      });
    }
  }

  return result;
}

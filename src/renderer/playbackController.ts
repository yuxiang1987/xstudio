// Independent 60 FPS playback controller with <video> seeking coalescing.
// Keeps high-frequency playback time out of React state and editorStore.

export interface SeekableVideo {
  seeking: boolean;
  currentTime: number;
  play(): Promise<void> | void;
  pause(): void;
}

export interface MappedSourceTime {
  clipId: string;
  sourceTime: number;
}

export interface PlaybackControllerOptions {
  getVideo: () => SeekableVideo | null;
  getTotalDuration: () => number;
  mapOutputToSource: (outputTime: number) => MappedSourceTime | null;
  onSyncPlayhead: (outputTime: number, forceTimecode: boolean) => void;
  onRender: (outputTime: number) => void;
  onPlaybackEnded: () => void;
  onAudioStart?: (sourceTime: number | null) => void;
  onAudioPause?: () => void;
  onAudioSeek?: (sourceTime: number | null) => void;
  onAudioTick?: (sourceTime: number | null, dtSec: number, isClipCut: boolean) => void;
  now?: () => number;
  scheduleFrame?: (cb: (timestamp: number) => void) => number;
  cancelFrame?: (id: number) => void;
  seekEpsilonSec?: number;
  playbackDriftSec?: number;
  startSyncEpsilonSec?: number;
  maxDeltaSec?: number;
}

export const DEFAULT_SEEK_EPSILON_SEC = 0.02;
export const DEFAULT_PLAYBACK_DRIFT_SEC = 0.08;
export const DEFAULT_START_SYNC_EPSILON_SEC = 0.05;
export const DEFAULT_MAX_DELTA_SEC = 0.1;

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

export class PlaybackController {
  private readonly getVideo: () => SeekableVideo | null;
  private readonly getTotalDuration: () => number;
  private readonly mapOutputToSource: (outputTime: number) => MappedSourceTime | null;
  private readonly onSyncPlayhead: (outputTime: number, forceTimecode: boolean) => void;
  private readonly onRender: (outputTime: number) => void;
  private readonly onPlaybackEnded: () => void;
  private readonly onAudioStart?: (sourceTime: number | null) => void;
  private readonly onAudioPause?: () => void;
  private readonly onAudioSeek?: (sourceTime: number | null) => void;
  private readonly onAudioTick?: (
    sourceTime: number | null,
    dtSec: number,
    isClipCut: boolean,
  ) => void;
  private readonly now: () => number;
  private readonly scheduleFrame: (cb: (timestamp: number) => void) => number;
  private readonly cancelFrame: (id: number) => void;
  private readonly seekEpsilonSec: number;
  private readonly playbackDriftSec: number;
  private readonly startSyncEpsilonSec: number;
  private readonly maxDeltaSec: number;

  private currentTime = 0;
  private pendingSeekTime: number | null = null;
  private rafId: number | null = null;
  private running = false;
  private lastFrameAt = 0;
  private lastClipId: string | null = null;

  constructor(options: PlaybackControllerOptions) {
    this.getVideo = options.getVideo;
    this.getTotalDuration = options.getTotalDuration;
    this.mapOutputToSource = options.mapOutputToSource;
    this.onSyncPlayhead = options.onSyncPlayhead;
    this.onRender = options.onRender;
    this.onPlaybackEnded = options.onPlaybackEnded;
    this.onAudioStart = options.onAudioStart;
    this.onAudioPause = options.onAudioPause;
    this.onAudioSeek = options.onAudioSeek;
    this.onAudioTick = options.onAudioTick;
    this.now = options.now ?? (() => performance.now());
    this.scheduleFrame = options.scheduleFrame ?? ((cb) => window.requestAnimationFrame(cb));
    this.cancelFrame = options.cancelFrame ?? ((id) => window.cancelAnimationFrame(id));
    this.seekEpsilonSec = options.seekEpsilonSec ?? DEFAULT_SEEK_EPSILON_SEC;
    this.playbackDriftSec = options.playbackDriftSec ?? DEFAULT_PLAYBACK_DRIFT_SEC;
    this.startSyncEpsilonSec = options.startSyncEpsilonSec ?? DEFAULT_START_SYNC_EPSILON_SEC;
    this.maxDeltaSec = options.maxDeltaSec ?? DEFAULT_MAX_DELTA_SEC;
  }

  getCurrentTime(): number {
    return this.currentTime;
  }

  getPendingSeekTime(): number | null {
    return this.pendingSeekTime;
  }

  isRunning(): boolean {
    return this.running;
  }

  clampToDuration(totalDuration: number): void {
    const safeTotal = Math.max(0, totalDuration);
    if (this.currentTime > safeTotal) {
      this.currentTime = safeTotal;
    }
  }

  clearPendingSeek(): void {
    this.pendingSeekTime = null;
  }

  requestSeek(targetSourceTime: number, epsilonSec = this.seekEpsilonSec): void {
    const video = this.getVideo();
    if (!video) {
      return;
    }
    if (video.seeking) {
      this.pendingSeekTime = targetSourceTime;
      return;
    }
    this.pendingSeekTime = null;
    if (Math.abs(video.currentTime - targetSourceTime) > epsilonSec) {
      video.currentTime = targetSourceTime;
    }
  }

  handleSeeked(): void {
    this.onRender(this.currentTime);
    if (this.pendingSeekTime === null) {
      return;
    }
    const next = this.pendingSeekTime;
    this.pendingSeekTime = null;
    this.requestSeek(next);
  }

  seekToOutputTime(outputTime: number): void {
    const total = Math.max(0, this.getTotalDuration());
    const clamped = clamp(outputTime, 0, total);
    this.currentTime = clamped;
    this.onSyncPlayhead(clamped, true);

    const mapped = this.mapOutputToSource(clamped);
    this.lastClipId = mapped?.clipId ?? null;
    if (mapped) {
      this.requestSeek(mapped.sourceTime, this.seekEpsilonSec);
    }
    this.onAudioSeek?.(mapped?.sourceTime ?? null);
    this.onRender(clamped);
  }

  start(): void {
    if (this.running) {
      return;
    }
    this.running = true;
    this.lastFrameAt = this.now();

    const mapped = this.mapOutputToSource(this.currentTime);
    this.lastClipId = mapped?.clipId ?? null;
    const video = this.getVideo();
    if (video && mapped) {
      this.requestSeek(mapped.sourceTime, this.startSyncEpsilonSec);
      void Promise.resolve(video.play()).catch(() => {});
    }
    this.onAudioStart?.(mapped?.sourceTime ?? null);
    this.rafId = this.scheduleFrame(this.step);
  }

  pause(): void {
    this.running = false;
    if (this.rafId !== null) {
      this.cancelFrame(this.rafId);
      this.rafId = null;
    }
    this.getVideo()?.pause();
    this.onAudioPause?.();
  }

  reset(): void {
    this.pause();
    this.clearPendingSeek();
    this.currentTime = 0;
    this.lastClipId = null;
  }

  dispose(): void {
    this.pause();
    this.clearPendingSeek();
  }

  private readonly step = (timestamp: number): void => {
    if (!this.running) {
      return;
    }
    const dt = clamp((timestamp - this.lastFrameAt) / 1000, 0, this.maxDeltaSec);
    this.lastFrameAt = timestamp;

    const total = Math.max(0, this.getTotalDuration());
    const nextTime = this.currentTime + dt;
    if (nextTime >= total) {
      this.currentTime = total;
      this.running = false;
      this.rafId = null;
      this.getVideo()?.pause();
      this.onAudioPause?.();
      this.onSyncPlayhead(total, true);
      this.onRender(total);
      this.onPlaybackEnded();
      return;
    }

    this.currentTime = nextTime;
    const mapped = this.mapOutputToSource(nextTime);
    const isClipCut =
      mapped !== null && this.lastClipId !== null && mapped.clipId !== this.lastClipId;
    this.lastClipId = mapped?.clipId ?? null;

    if (mapped) {
      if (isClipCut) {
        this.requestSeek(mapped.sourceTime, this.seekEpsilonSec);
      } else {
        this.requestSeek(mapped.sourceTime, this.playbackDriftSec);
      }
    }

    this.onAudioTick?.(mapped?.sourceTime ?? null, dt, isClipCut);
    this.onSyncPlayhead(nextTime, false);
    this.onRender(nextTime);
    this.rafId = this.scheduleFrame(this.step);
  };
}

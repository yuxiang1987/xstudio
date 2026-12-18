// Dual-stream <audio> + WebAudio preview mixer with FFmpeg-aligned sidechain ducking.
// Never uses AudioContext.decodeAudioData; taps raw mic signal BEFORE micGainNode.
// Aligns with docs/TDD.md:819-821 and src-tauri/src/media/export_pipeline.rs:450.

import type { AudioMixConfig } from '../core/types';

export const DUCKING_THRESHOLD_LINEAR = 0.0178; // ~ -35 dBFS
export const DUCKING_THRESHOLD_DB = 20 * Math.log10(DUCKING_THRESHOLD_LINEAR);
export const DUCKING_RATIO = 4; // 4:1
export const DUCKING_ATTACK_SEC = 0.06; // 60ms
export const DUCKING_RELEASE_SEC = 0.35; // 350ms
export const DUCKING_MAX_REDUCTION_DB = 12; // max ~ -12 dB attenuation
export const DUCKING_MIN_GAIN = Math.pow(10, -DUCKING_MAX_REDUCTION_DB / 20);
export const MAX_VOLUME_PERCENT = 150;
export const LIMITER_THRESHOLD_DB = -1.0; // -1.0 dBTP hard limiter (alimiter=limit=0.891)
export const LIMITER_KNEE_DB = 0;
export const LIMITER_RATIO = 20;
export const LIMITER_ATTACK_SEC = 0.005; // 5ms
export const LIMITER_RELEASE_SEC = 0.05; // 50ms
export const AUDIO_DRIFT_TOLERANCE_SEC = 0.08;
export const AUDIO_SEEK_EPSILON_SEC = 0.03;

const GAIN_SNAP_EPSILON = 1e-4;
const ANALYSER_FFT_SIZE = 1024;
const DEFAULT_MIX_CONFIG: AudioMixConfig = {
  systemVolume: 100,
  micVolume: 100,
  duckingEnabled: false,
};

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

/** Convert UI volume percentage (0..150) to linear GainNode gain (0.0..1.5). */
export function volumePercentToGain(percent: number): number {
  if (!Number.isFinite(percent)) {
    return 1.0;
  }
  return clamp(percent, 0, MAX_VOLUME_PERCENT) / 100;
}

/** Compute instantaneous peak linear amplitude from time-domain PCM samples. */
export function computePeakAmplitude(samples: ArrayLike<number>): number {
  let peak = 0;
  for (let i = 0; i < samples.length; i += 1) {
    const abs = Math.abs(samples[i]);
    if (abs > peak) {
      peak = abs;
    }
  }
  return peak;
}

/**
 * Compute target linear ducking gain for the system audio branch from the RAW
 * (pre-micGainNode) microphone peak level.
 */
export function computeTargetDuckingGain(
  rawMicLinearLevel: number,
  duckingEnabled: boolean,
  hasMicTrack: boolean,
): number {
  if (!duckingEnabled || !hasMicTrack) {
    return 1.0;
  }
  if (!Number.isFinite(rawMicLinearLevel) || rawMicLinearLevel <= DUCKING_THRESHOLD_LINEAR) {
    return 1.0;
  }
  const levelDb = 20 * Math.log10(rawMicLinearLevel);
  const excessDb = levelDb - DUCKING_THRESHOLD_DB;
  const reductionDb = Math.min(DUCKING_MAX_REDUCTION_DB, excessDb * (1 - 1 / DUCKING_RATIO));
  return clamp(Math.pow(10, -reductionDb / 20), DUCKING_MIN_GAIN, 1.0);
}

/** Advance one-pole exponential attack/release ducking gain envelope. */
export function stepDuckingEnvelope(
  currentGain: number,
  targetGain: number,
  dtSec: number,
): number {
  const safeCurrent = clamp(Number.isFinite(currentGain) ? currentGain : 1.0, DUCKING_MIN_GAIN, 1.0);
  const safeTarget = clamp(Number.isFinite(targetGain) ? targetGain : 1.0, DUCKING_MIN_GAIN, 1.0);
  if (!Number.isFinite(dtSec) || dtSec <= 0) {
    return safeCurrent;
  }
  const tau = safeTarget < safeCurrent ? DUCKING_ATTACK_SEC : DUCKING_RELEASE_SEC;
  const alpha = 1 - Math.exp(-dtSec / tau);
  const next = safeCurrent + (safeTarget - safeCurrent) * alpha;
  if (Math.abs(next - safeTarget) <= GAIN_SNAP_EPSILON) {
    return safeTarget;
  }
  return clamp(next, DUCKING_MIN_GAIN, 1.0);
}

type AudioContextCtor = typeof AudioContext;

function getAudioContextConstructor(): AudioContextCtor | null {
  if (typeof window === 'undefined') {
    return null;
  }
  const win = window as Window & {
    AudioContext?: AudioContextCtor;
    webkitAudioContext?: AudioContextCtor;
  };
  return win.AudioContext ?? win.webkitAudioContext ?? null;
}

export class PreviewAudioMixer {
  private sysElement: HTMLAudioElement | null = null;
  private micElement: HTMLAudioElement | null = null;
  private hasSystemTrack = false;
  private hasMicTrack = false;
  private mixConfig: AudioMixConfig = { ...DEFAULT_MIX_CONFIG };

  private audioCtx: AudioContext | null = null;
  private sysSource: MediaElementAudioSourceNode | null = null;
  private micSource: MediaElementAudioSourceNode | null = null;
  private sysGainNode: GainNode | null = null;
  private micGainNode: GainNode | null = null;
  private duckingGainNode: GainNode | null = null;
  private micAnalyser: AnalyserNode | null = null;
  private limiterNode: DynamicsCompressorNode | null = null;
  private analyserBuffer: Float32Array<ArrayBuffer> | null = null;
  private currentDuckingGain = 1.0;

  setTracks(
    sysElement: HTMLAudioElement | null,
    hasSystemTrack: boolean,
    micElement: HTMLAudioElement | null,
    hasMicTrack: boolean,
  ): void {
    const elementsChanged =
      this.sysElement !== sysElement ||
      this.micElement !== micElement ||
      this.hasSystemTrack !== hasSystemTrack ||
      this.hasMicTrack !== hasMicTrack;
    if (!elementsChanged) {
      return;
    }
    if (this.audioCtx) {
      this.dispose();
    }
    this.sysElement = sysElement;
    this.hasSystemTrack = hasSystemTrack && sysElement !== null;
    this.micElement = micElement;
    this.hasMicTrack = hasMicTrack && micElement !== null;
  }

  setMixConfig(config: AudioMixConfig): void {
    this.mixConfig = { ...config };
    this.applyVolumeGains();
    if (!this.mixConfig.duckingEnabled || !this.hasMicTrack) {
      this.currentDuckingGain = 1.0;
      this.applyDuckingGain();
    }
  }

  /** Call synchronously inside a user gesture handler to satisfy WebView2 autoplay rules. */
  unlock(): void {
    if (!this.hasSystemTrack && !this.hasMicTrack) {
      return;
    }
    this.ensureGraph();
    if (this.audioCtx && this.audioCtx.state === 'suspended') {
      void this.audioCtx.resume().catch(() => {});
    }
  }

  start(sourceTime: number | null): void {
    if (!this.hasSystemTrack && !this.hasMicTrack) {
      return;
    }
    this.unlock();
    this.forEachActiveElement((el) => {
      if (sourceTime !== null) {
        this.syncElementTime(el, sourceTime, AUDIO_SEEK_EPSILON_SEC);
      }
      void el.play().catch(() => {});
    });
  }

  pause(): void {
    this.forEachActiveElement((el) => {
      el.pause();
    });
    this.currentDuckingGain = 1.0;
    this.applyDuckingGain();
  }

  seek(sourceTime: number | null): void {
    if (sourceTime === null) {
      return;
    }
    this.forEachActiveElement((el) => {
      this.syncElementTime(el, sourceTime, AUDIO_SEEK_EPSILON_SEC);
    });
  }

  tick(sourceTime: number | null, dtSec: number, isClipCut: boolean): void {
    if (!this.hasSystemTrack && !this.hasMicTrack) {
      return;
    }
    if (sourceTime !== null) {
      const tolerance = isClipCut ? AUDIO_SEEK_EPSILON_SEC : AUDIO_DRIFT_TOLERANCE_SEC;
      this.forEachActiveElement((el) => {
        if (!el.seeking) {
          this.syncElementTime(el, sourceTime, tolerance);
        }
        if (el.paused && !el.ended) {
          void el.play().catch(() => {});
        }
      });
    }

    if (!this.duckingGainNode || !this.audioCtx) {
      return;
    }

    let rawMicPeak = 0;
    if (
      this.mixConfig.duckingEnabled &&
      this.hasMicTrack &&
      this.micAnalyser &&
      this.analyserBuffer
    ) {
      this.micAnalyser.getFloatTimeDomainData(this.analyserBuffer);
      rawMicPeak = computePeakAmplitude(this.analyserBuffer);
    }

    const targetGain = computeTargetDuckingGain(
      rawMicPeak,
      this.mixConfig.duckingEnabled,
      this.hasMicTrack,
    );
    const nextGain = stepDuckingEnvelope(this.currentDuckingGain, targetGain, dtSec);
    if (nextGain !== this.currentDuckingGain) {
      this.currentDuckingGain = nextGain;
      this.applyDuckingGain();
    }
  }

  dispose(): void {
    this.forEachActiveElement((el) => {
      el.pause();
    });
    try {
      this.sysSource?.disconnect();
    } catch {}
    try {
      this.micSource?.disconnect();
    } catch {}
    try {
      this.duckingGainNode?.disconnect();
    } catch {}
    try {
      this.sysGainNode?.disconnect();
    } catch {}
    try {
      this.micGainNode?.disconnect();
    } catch {}
    try {
      this.micAnalyser?.disconnect();
    } catch {}
    try {
      this.limiterNode?.disconnect();
    } catch {}

    const ctx = this.audioCtx;
    this.sysElement = null;
    this.micElement = null;
    this.hasSystemTrack = false;
    this.hasMicTrack = false;
    this.audioCtx = null;
    this.sysSource = null;
    this.micSource = null;
    this.duckingGainNode = null;
    this.sysGainNode = null;
    this.micGainNode = null;
    this.micAnalyser = null;
    this.limiterNode = null;
    this.analyserBuffer = null;
    this.currentDuckingGain = 1.0;

    if (ctx && ctx.state !== 'closed') {
      void ctx.close().catch(() => {});
    }
  }

  private ensureGraph(): void {
    if (this.audioCtx) {
      return;
    }
    const Ctor = getAudioContextConstructor();
    if (!Ctor) {
      return;
    }

    const ctx = new Ctor();
    const limiter = ctx.createDynamicsCompressor();
    limiter.threshold.value = LIMITER_THRESHOLD_DB;
    limiter.knee.value = LIMITER_KNEE_DB;
    limiter.ratio.value = LIMITER_RATIO;
    limiter.attack.value = LIMITER_ATTACK_SEC;
    limiter.release.value = LIMITER_RELEASE_SEC;
    limiter.connect(ctx.destination);

    this.audioCtx = ctx;
    this.limiterNode = limiter;

    if (this.hasSystemTrack && this.sysElement) {
      const sysSource = ctx.createMediaElementSource(this.sysElement);
      const duckingGain = ctx.createGain();
      duckingGain.gain.value = 1.0;
      const sysGain = ctx.createGain();
      sysGain.gain.value = volumePercentToGain(this.mixConfig.systemVolume);
      sysSource.connect(duckingGain);
      duckingGain.connect(sysGain);
      sysGain.connect(limiter);
      this.sysSource = sysSource;
      this.duckingGainNode = duckingGain;
      this.sysGainNode = sysGain;
    }

    if (this.hasMicTrack && this.micElement) {
      const micSource = ctx.createMediaElementSource(this.micElement);
      const analyser = ctx.createAnalyser();
      analyser.fftSize = ANALYSER_FFT_SIZE;
      const micGain = ctx.createGain();
      micGain.gain.value = volumePercentToGain(this.mixConfig.micVolume);

      // Tap raw mic signal BEFORE micGainNode to mirror FFmpeg asplit -> sidechaincompress.
      micSource.connect(analyser);
      micSource.connect(micGain);
      micGain.connect(limiter);

      this.micSource = micSource;
      this.micAnalyser = analyser;
      this.micGainNode = micGain;
      this.analyserBuffer = new Float32Array(new ArrayBuffer(ANALYSER_FFT_SIZE * 4));
    }
  }

  private applyVolumeGains(): void {
    const now = this.audioCtx?.currentTime;
    if (this.sysGainNode) {
      const gain = volumePercentToGain(this.mixConfig.systemVolume);
      if (now !== undefined) {
        this.sysGainNode.gain.setTargetAtTime(gain, now, 0.01);
      } else {
        this.sysGainNode.gain.value = gain;
      }
    }
    if (this.micGainNode) {
      const gain = volumePercentToGain(this.mixConfig.micVolume);
      if (now !== undefined) {
        this.micGainNode.gain.setTargetAtTime(gain, now, 0.01);
      } else {
        this.micGainNode.gain.value = gain;
      }
    }
  }

  private applyDuckingGain(): void {
    if (!this.duckingGainNode) {
      return;
    }
    if (this.audioCtx) {
      this.duckingGainNode.gain.setValueAtTime(this.currentDuckingGain, this.audioCtx.currentTime);
    } else {
      this.duckingGainNode.gain.value = this.currentDuckingGain;
    }
  }

  private forEachActiveElement(fn: (el: HTMLAudioElement) => void): void {
    if (this.hasSystemTrack && this.sysElement) {
      fn(this.sysElement);
    }
    if (this.hasMicTrack && this.micElement) {
      fn(this.micElement);
    }
  }

  private syncElementTime(el: HTMLAudioElement, targetSec: number, epsilonSec: number): void {
    const safeTarget = Math.max(0, targetSec);
    if (Math.abs(el.currentTime - safeTarget) > epsilonSec) {
      try {
        el.currentTime = safeTarget;
      } catch {
        // Ignore seek failures while metadata is not yet loaded.
      }
    }
  }
}

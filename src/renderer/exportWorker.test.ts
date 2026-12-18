// @ts-expect-error -- @types/bun is not installed in package.json.
import { describe, expect, test } from 'bun:test';
import type { ProjectSchema } from '../core/types';
import {
  DEFAULT_MAX_IN_FLIGHT,
  ExactFrameStreamReader,
  LARGE_FRAME_THRESHOLD_BYTES,
  type ExportWorkerEvent,
  cancelActiveExport,
  resolveMaxInFlight,
  runExport,
} from './exportWorker';

function makeProject(): ProjectSchema {
  return {
    schemaVersion: 1,
    projectId: 'p-test',
    title: 'test',
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
    sourceMedia: {
      videoFile: 'raw_screen.mp4',
      systemAudioFile: null,
      micAudioFile: null,
      pointerFile: 'pointer.json',
      waveformFile: null,
      width: 2,
      height: 2,
      fps: 30,
      durationSec: 0.2,
      hasSystemAudio: false,
      hasMicAudio: false,
    },
    clips: [{ id: 'c1', label: 'A', sourceStart: 0, sourceEnd: 0.2 }],
    markers: [],
    zooms: [],
    appearance: {
      backgroundId: 'ocean',
      aspectRatio: '16:9',
      padding: 0,
      cornerRadius: 0,
      shadowIntensity: 0,
      frameStyle: 'none',
      tilt3D: false,
    },
    cursor: {
      style: 'hidden',
      scale: 1,
      smoothness: 0,
      clickRipple: false,
      autoHideIdle: false,
    },
    audioMix: {
      systemVolume: 100,
      micVolume: 100,
      duckingEnabled: false,
    },
    exportPreset: {
      format: 'mp4_h264',
      resolution: '1080p',
      fps: 30,
    },
  };
}

describe('exportWorker helpers and backpressure', () => {
  test('resolveMaxInFlight converges to 1 above 16 MiB (e.g. 4K)', () => {
    expect(DEFAULT_MAX_IN_FLIGHT).toBe(2);
    expect(LARGE_FRAME_THRESHOLD_BYTES).toBe(16 * 1024 * 1024);
    expect(resolveMaxInFlight(1920 * 1080 * 4)).toBe(2);
    expect(resolveMaxInFlight(2560 * 1440 * 4)).toBe(2);
    expect(resolveMaxInFlight(3840 * 2160 * 4)).toBe(1);
  });

  test('ExactFrameStreamReader reassembles chunked frames and clears leftover', async () => {
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new Uint8Array([1, 2, 3]));
        controller.enqueue(new Uint8Array([4, 5, 6, 7, 8]));
        controller.close();
      },
    });
    const reader = new ExactFrameStreamReader(stream.getReader(), 4);
    const out = new Uint8Array(4);
    expect(await reader.readFrameInto(out)).toBe(true);
    expect(Array.from(out)).toEqual([1, 2, 3, 4]);
    reader.clear();
    expect(await reader.readFrameInto(out)).toBe(false);
  });

  test('waits for in-flight slot before getImageData and closes every VideoFrame', async () => {
    const origFetch = globalThis.fetch;
    const origOffscreen = globalThis.OffscreenCanvas;
    const origVideoFrame = (globalThis as unknown as { VideoFrame?: unknown }).VideoFrame;

    const events: string[] = [];
    let closedFrames = 0;
    let openFrames = 0;
    const pendingUploads: Array<() => void> = [];

    class StubVideoFrame {
      constructor(
        public readonly data: Uint8Array,
        public readonly init: Record<string, unknown>,
      ) {
        openFrames += 1;
      }
      close() {
        closedFrames += 1;
        openFrames -= 1;
      }
    }

    class StubOffscreenCanvas {
      constructor(
        public width: number,
        public height: number,
      ) {}
      getContext() {
        const selfCanvas = this;
        return {
          save: () => {},
          restore: () => {},
          beginPath: () => {},
          closePath: () => {},
          moveTo: () => {},
          arcTo: () => {},
          clip: () => {},
          fillRect: () => {},
          drawImage: () => {},
          translate: () => {},
          scale: () => {},
          createLinearGradient: () => ({ addColorStop: () => {} }),
          getImageData: () => {
            events.push(`getImageData(inFlight=${pendingUploads.length})`);
            return { data: new Uint8ClampedArray(selfCanvas.width * selfCanvas.height * 4) };
          },
        };
      }
    }

    const totalFrames = 4;
    const frameBytes = 2 * 2 * 4;

    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith('/source-stream')) {
        let sent = 0;
        const body = new ReadableStream<Uint8Array>({
          pull(controller) {
            if (sent < totalFrames) {
              controller.enqueue(new Uint8Array(frameBytes).fill(sent + 1));
              sent += 1;
            } else {
              controller.close();
            }
          },
        });
        return new Response(body, { status: 200 });
      }
      return new Promise<Response>((resolve, reject) => {
        const onAbort = () => reject(new DOMException('aborted', 'AbortError'));
        init?.signal?.addEventListener('abort', onAbort, { once: true });
        pendingUploads.push(() => {
          init?.signal?.removeEventListener('abort', onAbort);
          resolve(new Response(null, { status: 200 }));
        });
      });
    }) as typeof fetch;

    (globalThis as unknown as { OffscreenCanvas: unknown }).OffscreenCanvas = StubOffscreenCanvas;
    (globalThis as unknown as { VideoFrame: unknown }).VideoFrame = StubVideoFrame;

    try {
      const posted: ExportWorkerEvent[] = [];
      const runPromise = runExport(
        {
          cmd: 'START',
          port: 12345,
          authToken: '0'.repeat(32),
          width: 2,
          height: 2,
          decodeWidth: 2,
          decodeHeight: 2,
          fps: 30,
          totalFrames,
          project: makeProject(),
          pointerTrack: null,
        },
        (evt) => posted.push(evt),
      );

      for (let i = 0; i < 10; i += 1) {
        await Promise.resolve();
        await new Promise((r) => setTimeout(r, 1));
      }
      expect(pendingUploads.length).toBe(2);
      expect(events).toEqual(['getImageData(inFlight=0)', 'getImageData(inFlight=1)']);
      expect(openFrames).toBe(0);
      expect(closedFrames).toBe(3);

      while (posted.length === 0) {
        const next = pendingUploads.shift();
        if (next) next();
        await new Promise((r) => setTimeout(r, 1));
      }
      await runPromise;

      expect(posted).toEqual([{ cmd: 'FRAMES_DONE' }]);
      expect(closedFrames).toBe(totalFrames);
      expect(openFrames).toBe(0);
    } finally {
      globalThis.fetch = origFetch;
      globalThis.OffscreenCanvas = origOffscreen;
      (globalThis as unknown as { VideoFrame?: unknown }).VideoFrame = origVideoFrame;
    }
  });

  test('cancelActiveExport aborts inflight upload and does not emit FRAMES_DONE', async () => {
    const origFetch = globalThis.fetch;
    const origOffscreen = globalThis.OffscreenCanvas;
    const origVideoFrame = (globalThis as unknown as { VideoFrame?: unknown }).VideoFrame;
    let aborted = false;

    class StubOffscreenCanvas {
      constructor(
        public width: number,
        public height: number,
      ) {}
      getContext() {
        return {
          save: () => {},
          restore: () => {},
          beginPath: () => {},
          closePath: () => {},
          moveTo: () => {},
          arcTo: () => {},
          clip: () => {},
          fillRect: () => {},
          drawImage: () => {},
          translate: () => {},
          scale: () => {},
          createLinearGradient: () => ({ addColorStop: () => {} }),
          getImageData: () => ({ data: new Uint8ClampedArray(16) }),
        };
      }
    }
    class StubVideoFrame {
      close() {}
    }

    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      if (String(input).endsWith('/source-stream')) {
        const body = new ReadableStream<Uint8Array>({
          pull(controller) {
            controller.enqueue(new Uint8Array(16));
          },
        });
        return new Response(body, { status: 200 });
      }
      return new Promise<Response>((_resolve, reject) => {
        init?.signal?.addEventListener('abort', () => {
          aborted = true;
          reject(new DOMException('aborted', 'AbortError'));
        });
      });
    }) as typeof fetch;

    (globalThis as unknown as { OffscreenCanvas: unknown }).OffscreenCanvas = StubOffscreenCanvas;
    (globalThis as unknown as { VideoFrame: unknown }).VideoFrame = StubVideoFrame;

    try {
      const posted: ExportWorkerEvent[] = [];
      const runPromise = runExport(
        {
          cmd: 'START',
          port: 12345,
          authToken: '0'.repeat(32),
          width: 2,
          height: 2,
          decodeWidth: 2,
          decodeHeight: 2,
          fps: 30,
          totalFrames: 100,
          project: makeProject(),
          pointerTrack: null,
        },
        (evt) => posted.push(evt),
      );

      await new Promise((r) => setTimeout(r, 10));
      cancelActiveExport();
      await runPromise.catch(() => {});

      expect(aborted).toBe(true);
      expect(posted).toEqual([]);
    } finally {
      globalThis.fetch = origFetch;
      globalThis.OffscreenCanvas = origOffscreen;
      (globalThis as unknown as { VideoFrame?: unknown }).VideoFrame = origVideoFrame;
    }
  });
});

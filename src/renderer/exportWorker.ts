// Dedicated offline export Web Worker using OffscreenCanvas.
// Reuses the single source-of-truth `renderCompositeFrame` renderer and maintains
// bounded in-flight backpressure (maxInFlight = 2) against the local 127.0.0.1 loopback server.

import { PointerTrackEngine } from '../core/pointerTrack';
import { TimelineMap } from '../core/timelineOps';
import type { PointerTrackFile, ProjectSchema } from '../core/types';
import { evaluateZoomState } from '../core/zoomInterpolator';
import { renderCompositeFrame } from './compositeRenderer';

const MAX_IN_FLIGHT = 2;

export type ExportWorkerCommand =
  | {
      cmd: 'START';
      port: number;
      authToken: string;
      width: number;
      height: number;
      decodeWidth: number;
      decodeHeight: number;
      fps: 30 | 60;
      totalFrames: number;
      project: ProjectSchema;
      pointerTrack: PointerTrackFile | null;
    }
  | { cmd: 'CANCEL' };

export type ExportWorkerEvent =
  | { cmd: 'FRAMES_DONE' }
  | { cmd: 'ERROR'; message: string };

interface MinimalWorkerScope {
  postMessage(message: ExportWorkerEvent): void;
  onmessage: ((event: MessageEvent<ExportWorkerCommand>) => void) | null;
}

const workerScope = self as unknown as MinimalWorkerScope;

let activeAbort: AbortController | null = null;
let activeReader: ReadableStreamDefaultReader<Uint8Array> | null = null;
let cancelled = false;

function getErrorMessage(err: unknown): string {
  if (err && typeof err === 'object' && 'message' in err) {
    return String((err as { message: unknown }).message);
  }
  return String(err);
}

class ExactFrameStreamReader {
  private readonly reader: ReadableStreamDefaultReader<Uint8Array>;
  private readonly frameBytes: number;
  private leftover: Uint8Array | null = null;
  private leftoverOffset = 0;

  constructor(reader: ReadableStreamDefaultReader<Uint8Array>, frameBytes: number) {
    this.reader = reader;
    this.frameBytes = frameBytes;
  }

  async readFrameInto(target: Uint8Array): Promise<boolean> {
    let written = 0;
    while (written < this.frameBytes) {
      if (this.leftover && this.leftoverOffset < this.leftover.byteLength) {
        const available = this.leftover.byteLength - this.leftoverOffset;
        const take = Math.min(available, this.frameBytes - written);
        target.set(
          this.leftover.subarray(this.leftoverOffset, this.leftoverOffset + take),
          written,
        );
        this.leftoverOffset += take;
        written += take;
        if (this.leftoverOffset >= this.leftover.byteLength) {
          this.leftover = null;
          this.leftoverOffset = 0;
        }
        continue;
      }

      const { value, done } = await this.reader.read();
      if (done || !value) {
        if (written === 0) {
          return false;
        }
        throw new Error('导出源帧流意外提前断开');
      }
      if (value.byteLength === 0) {
        continue;
      }
      this.leftover = value;
      this.leftoverOffset = 0;
    }
    return true;
  }
}

async function runExport(cmd: Extract<ExportWorkerCommand, { cmd: 'START' }>): Promise<void> {
  cancelled = false;
  const controller = new AbortController();
  activeAbort = controller;

  const {
    port,
    authToken,
    width,
    height,
    decodeWidth,
    decodeHeight,
    fps,
    totalFrames,
    project,
    pointerTrack,
  } = cmd;

  const baseUrl = `http://127.0.0.1:${port}`;
  const sourceUrl = `${baseUrl}/source-stream`;
  const frameUrl = `${baseUrl}/frame`;

  const sourceResp = await fetch(sourceUrl, {
    method: 'GET',
    headers: { 'X-Auth-Token': authToken },
    signal: controller.signal,
  });
  if (!sourceResp.ok || !sourceResp.body) {
    throw new Error(`拉取导出源帧流失败 (HTTP ${sourceResp.status})`);
  }

  const reader = sourceResp.body.getReader();
  activeReader = reader;

  const decodeFrameBytes = decodeWidth * decodeHeight * 4;
  const frameReader = new ExactFrameStreamReader(reader, decodeFrameBytes);
  const srcBuffer = new Uint8ClampedArray(decodeFrameBytes);
  const srcByteView = new Uint8Array(srcBuffer.buffer, srcBuffer.byteOffset, srcBuffer.byteLength);
  const srcImageData = new ImageData(srcBuffer, decodeWidth, decodeHeight);

  const srcCanvas = new OffscreenCanvas(decodeWidth, decodeHeight);
  const srcCtx = srcCanvas.getContext('2d', { willReadFrequently: true });
  if (!srcCtx) {
    throw new Error('无法初始化导出源帧 OffscreenCanvas 上下文');
  }

  const outCanvas = new OffscreenCanvas(width, height);
  const outCtx = outCanvas.getContext('2d', { willReadFrequently: true });
  if (!outCtx) {
    throw new Error('无法初始化导出合成 OffscreenCanvas 上下文');
  }

  const timelineMap = new TimelineMap(project.clips);
  const pointerEngine = pointerTrack ? new PointerTrackEngine(pointerTrack) : null;

  const inFlight = new Set<Promise<void>>();
  let firstUploadError: Error | null = null;

  const enqueueFrameUpload = (frameIdx: number, body: Uint8Array): void => {
    const task = fetch(frameUrl, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/octet-stream',
        'X-Auth-Token': authToken,
        'X-Frame-Index': String(frameIdx),
      },
      body: body as BodyInit,
      signal: controller.signal,
    })
      .then((resp) => {
        if (!resp.ok) {
          throw new Error(`推送导出帧失败 (HTTP ${resp.status})`);
        }
      })
      .catch((err) => {
        if (!cancelled && !firstUploadError) {
          firstUploadError = err instanceof Error ? err : new Error(getErrorMessage(err));
          controller.abort();
        }
      })
      .finally(() => {
        inFlight.delete(task);
      });
    inFlight.add(task);
  };

  try {
    for (let frameIdx = 0; frameIdx < totalFrames; frameIdx += 1) {
      if (cancelled || firstUploadError) {
        break;
      }

      const gotFrame = await frameReader.readFrameInto(srcByteView);
      if (!gotFrame) {
        throw new Error(`导出源帧数量不足：已读取 ${frameIdx} / ${totalFrames}`);
      }
      if (cancelled || firstUploadError) {
        break;
      }

      srcCtx.putImageData(srcImageData, 0, 0);

      const outputTime = Math.min(timelineMap.totalDuration, frameIdx / fps);
      const mapped = timelineMap.outputToSource(outputTime);
      const sourceTime = mapped ? mapped.sourceTime : 0;

      const pointerEval = pointerEngine
        ? pointerEngine.evaluate(sourceTime, project.cursor)
        : null;
      const zoomState = evaluateZoomState(
        project.zooms,
        outputTime,
        pointerEval?.position ?? null,
      );

      renderCompositeFrame(outCtx, srcCanvas, {
        width,
        height,
        sourceWidth: project.sourceMedia.width || width,
        sourceHeight: project.sourceMedia.height || height,
        appearance: project.appearance,
        zoom: { scale: zoomState.scale, focus: zoomState.focus },
        outputTimeSec: outputTime,
        cursor:
          pointerEval && pointerEval.inBounds
            ? {
              position: pointerEval.position,
              opacity: pointerEval.opacity,
              rotationRadians: pointerEval.rotationRadians,
              pressScale: pointerEval.pressScale,
              clickPhase: pointerEval.clickPhase,
              style: project.cursor.style,
              scale: project.cursor.scale,
              cursorKind: pointerEval.cursorKind,
            }
          : null,
      });

      const outImageData = outCtx.getImageData(0, 0, width, height);
      const body = new Uint8Array(
        outImageData.data.buffer,
        outImageData.data.byteOffset,
        outImageData.data.byteLength,
      );

      while (inFlight.size >= MAX_IN_FLIGHT && !cancelled && !firstUploadError) {
        await Promise.race(inFlight);
      }
      if (cancelled || firstUploadError) {
        break;
      }

      enqueueFrameUpload(frameIdx, body);
    }

    if (inFlight.size > 0) {
      await Promise.all(inFlight);
    }
    if (firstUploadError) {
      throw firstUploadError;
    }
    if (!cancelled) {
      workerScope.postMessage({ cmd: 'FRAMES_DONE' });
    }
  } finally {
    activeReader = null;
    activeAbort = null;
    await reader.cancel().catch(() => {});
  }
}

workerScope.onmessage = (event: MessageEvent<ExportWorkerCommand>) => {
  const msg = event.data;
  if (msg.cmd === 'CANCEL') {
    cancelled = true;
    activeAbort?.abort();
    const reader = activeReader;
    activeReader = null;
    void reader?.cancel().catch(() => {});
    return;
  }

  if (msg.cmd === 'START') {
    void runExport(msg).catch((err) => {
      if (cancelled) {
        return;
      }
      workerScope.postMessage({ cmd: 'ERROR', message: getErrorMessage(err) });
    });
  }
};

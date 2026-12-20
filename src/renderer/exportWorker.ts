// Dedicated offline export Web Worker using OffscreenCanvas.
// Reuses the single source-of-truth `renderCompositeFrame` renderer and maintains
// bounded in-flight backpressure (maxInFlight = 2) against the local 127.0.0.1 loopback server.

import { PointerTrackEngine } from '../core/pointerTrack';
import { TimelineMap } from '../core/timelineOps';
import type { PointerTrackFile, ProjectSchema } from '../core/types';
import { evaluateZoomState } from '../core/zoomInterpolator';
import { renderCompositeFrame } from './compositeRenderer';

export const DEFAULT_MAX_IN_FLIGHT = 2;
export const LARGE_FRAME_THRESHOLD_BYTES = 16 * 1024 * 1024;

/**
 * 动态计算前端在途帧并发上限，与 Rust 侧 `compute_export_buffer_budget` 保持一致。
 * 4K（约 31.64 MiB/帧）场景收敛为 1，避免多帧 RGBA 同时滞留前端堆内存。
 */
export function resolveMaxInFlight(frameBytes: number): number {
  return frameBytes > LARGE_FRAME_THRESHOLD_BYTES ? 1 : DEFAULT_MAX_IN_FLIGHT;
}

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

const workerScope =
  typeof self !== 'undefined' ? (self as unknown as MinimalWorkerScope) : null;

let activeAbort: AbortController | null = null;
let activeReader: ReadableStreamDefaultReader<Uint8Array> | null = null;
let activeFrameReader: ExactFrameStreamReader | null = null;
let cancelled = false;

function getErrorMessage(err: unknown): string {
  if (err && typeof err === 'object' && 'message' in err) {
    return String((err as { message: unknown }).message);
  }
  return String(err);
}

export class ExactFrameStreamReader {
  private readonly reader: ReadableStreamDefaultReader<Uint8Array>;
  private readonly frameBytes: number;
  private leftover: Uint8Array | null = null;
  private leftoverOffset = 0;

  constructor(reader: ReadableStreamDefaultReader<Uint8Array>, frameBytes: number) {
    this.reader = reader;
    this.frameBytes = frameBytes;
  }

  clear(): void {
    this.leftover = null;
    this.leftoverOffset = 0;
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

export function cancelActiveExport(): void {
  cancelled = true;
  activeAbort?.abort();
  activeFrameReader?.clear();
  activeFrameReader = null;
  const reader = activeReader;
  activeReader = null;
  void reader?.cancel().catch(() => {});
}

export async function runExport(
  cmd: Extract<ExportWorkerCommand, { cmd: 'START' }>,
  postEvent: (event: ExportWorkerEvent) => void = (evt) => workerScope?.postMessage(evt),
): Promise<void> {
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
  const outFrameBytes = width * height * 4;
  const maxInFlight = resolveMaxInFlight(outFrameBytes);
  const frameReader = new ExactFrameStreamReader(reader, decodeFrameBytes);
  activeFrameReader = frameReader;

  let srcBuffer: Uint8ClampedArray | null = new Uint8ClampedArray(decodeFrameBytes);
  let srcByteView: Uint8Array | null = new Uint8Array(
    srcBuffer.buffer,
    srcBuffer.byteOffset,
    srcBuffer.byteLength,
  );
  const useVideoFrame = typeof VideoFrame === 'function';
  let srcImageData: ImageData | null = useVideoFrame
    ? null
    : new ImageData(srcBuffer as Uint8ClampedArray<ArrayBuffer>, decodeWidth, decodeHeight);
  let srcCanvas: OffscreenCanvas | null = useVideoFrame
    ? null
    : new OffscreenCanvas(decodeWidth, decodeHeight);
  const srcCtx = srcCanvas ? srcCanvas.getContext('2d', { willReadFrequently: true }) : null;
  if (!useVideoFrame && !srcCtx) {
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

      const outputTime = Math.min(timelineMap.totalDuration, frameIdx / fps);

      const pointerEval = pointerEngine
        ? pointerEngine.evaluateAtOutput(outputTime, timelineMap, project.cursor)
        : null;
      const zoomState = evaluateZoomState(
        project.zooms,
        outputTime,
        pointerEval?.position ?? null,
      );

      const frameScene = {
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
                clickEffect: project.cursor.clickEffect,
                scale: project.cursor.scale,
                cursorKind: pointerEval.cursorKind,
              }
            : null,
      };

      if (useVideoFrame) {
        const videoFrame = new VideoFrame(srcByteView, {
          format: 'RGBA',
          codedWidth: decodeWidth,
          codedHeight: decodeHeight,
          timestamp: Math.round((frameIdx * 1_000_000) / fps),
        });
        try {
          renderCompositeFrame(outCtx, videoFrame, frameScene);
        } finally {
          videoFrame.close();
        }
      } else if (srcCtx && srcImageData && srcCanvas) {
        srcCtx.putImageData(srcImageData, 0, 0);
        renderCompositeFrame(outCtx, srcCanvas, frameScene);
      }

      // 先等待在途槽位释放再调用 getImageData，防止 4K 场景额外驻留 1 帧 RGBA 缓冲。
      while (inFlight.size >= maxInFlight && !cancelled && !firstUploadError) {
        await Promise.race(inFlight);
      }
      if (cancelled || firstUploadError) {
        break;
      }

      const outImageData = outCtx.getImageData(0, 0, width, height);
      const body = new Uint8Array(
        outImageData.data.buffer,
        outImageData.data.byteOffset,
        outImageData.data.byteLength,
      );

      enqueueFrameUpload(frameIdx, body);
    }

    if (inFlight.size > 0) {
      await Promise.all(inFlight);
    }
    if (firstUploadError) {
      throw firstUploadError;
    }
    if (!cancelled) {
      postEvent({ cmd: 'FRAMES_DONE' });
    }
  } finally {
    activeReader = null;
    activeAbort = null;
    activeFrameReader = null;
    frameReader.clear();
    srcBuffer = null;
    srcByteView = null;
    srcImageData = null;
    if (srcCanvas) {
      srcCanvas.width = 0;
      srcCanvas.height = 0;
      srcCanvas = null;
    }
    outCanvas.width = 0;
    outCanvas.height = 0;
    controller.abort();
    await reader.cancel().catch(() => {});
  }
}

if (workerScope && typeof workerScope.postMessage === 'function') {
  workerScope.onmessage = (event: MessageEvent<ExportWorkerCommand>) => {
    const msg = event.data;
    if (msg.cmd === 'CANCEL') {
      cancelActiveExport();
      return;
    }

    if (msg.cmd === 'START') {
      void runExport(msg, (evt) => workerScope.postMessage(evt)).catch((err) => {
        if (cancelled) {
          return;
        }
        workerScope.postMessage({ cmd: 'ERROR', message: getErrorMessage(err) });
      });
    }
  };
}

import { useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { save } from '@tauri-apps/plugin-dialog';
import { TimelineMap } from '../core/timelineOps';
import type {
  AppEventMap,
  PointerTrackFile,
  ProjectSchema,
} from '../core/types';
import type { ExportWorkerCommand, ExportWorkerEvent } from '../renderer/exportWorker';
import { ipcClient } from '../store/ipcClient';

const EXPORT_WIDTH = 1920;
const EXPORT_HEIGHT = 1080;

export interface ExportModalProps {
  projectFilePath: string;
  project: ProjectSchema;
  videoUrl: string;
  pointerTrack: PointerTrackFile | null;
  onClose: () => void;
  onComplete: (outputPath: string, returnToRecorder: boolean) => void;
}

function getErrorMessage(err: unknown): string {
  if (err && typeof err === 'object' && 'message' in err) {
    return String((err as { message: unknown }).message);
  }
  return String(err);
}

export function ExportModal({
  projectFilePath,
  project,
  videoUrl: _videoUrl,
  pointerTrack,
  onClose,
  onComplete,
}: ExportModalProps) {
  const [fps, setFps] = useState<30 | 60>(project.exportPreset.fps);
  const [returnToRecorder, setReturnToRecorder] = useState(true);
  const [exporting, setExporting] = useState(false);
  const [percent, setPercent] = useState(0);
  const [encoderName, setEncoderName] = useState<string>('');
  const [statusText, setStatusText] = useState<string>('就绪（1080p MP4 H.264）');
  const [errorText, setErrorText] = useState<string | null>(null);

  const exportIdRef = useRef<string | null>(null);
  const cancelledRef = useRef<boolean>(false);
  const workerRef = useRef<Worker | null>(null);
  const workerRejectRef = useRef<((reason?: unknown) => void) | null>(null);

  const terminateWorker = (notifyCancel: boolean) => {
    const worker = workerRef.current;
    workerRef.current = null;
    if (worker) {
      if (notifyCancel) {
        const cancelMsg: ExportWorkerCommand = { cmd: 'CANCEL' };
        try {
          worker.postMessage(cancelMsg);
        } catch {
          // Worker may already be terminating.
        }
      }
      worker.terminate();
    }
    const reject = workerRejectRef.current;
    workerRejectRef.current = null;
    if (notifyCancel && reject) {
      reject(new DOMException('导出已取消', 'AbortError'));
    }
  };

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    void listen<AppEventMap['export://progress']>('export://progress', (event) => {
      if (!active) return;
      if (exportIdRef.current && event.payload.exportId !== exportIdRef.current) {
        return;
      }
      setPercent(Math.round(event.payload.percent));
      setEncoderName(event.payload.activeEncoder);
      setStatusText(
        `已编码 ${event.payload.encodedFrames} / ${event.payload.totalFrames} 帧 (${event.payload.speedFps.toFixed(1)} FPS)`,
      );
    }).then((fn) => {
      if (!active) {
        fn();
        return;
      }
      unlisten = fn;
    });
    return () => {
      active = false;
      unlisten?.();
      cancelledRef.current = true;
      terminateWorker(true);
      const id = exportIdRef.current;
      if (id) {
        exportIdRef.current = null;
        void ipcClient.cancelExportSession({ exportId: id }).catch(() => {});
      }
    };
  }, []);

  const handleCancel = async () => {
    cancelledRef.current = true;
    terminateWorker(true);
    const id = exportIdRef.current;
    if (id) {
      exportIdRef.current = null;
      await ipcClient.cancelExportSession({ exportId: id }).catch(() => {});
    }
    setExporting(false);
    setStatusText('导出已取消');
  };

  const handleStartExport = async () => {
    setErrorText(null);
    const outputPath = await save({
      defaultPath: `${project.title || 'export'}.mp4`,
      filters: [{ name: 'MP4 视频', extensions: ['mp4'] }],
    });
    if (!outputPath) {
      return;
    }

    const timelineMap = new TimelineMap(project.clips);
    const totalFrames = Math.max(1, Math.ceil(timelineMap.totalDuration * fps));
    cancelledRef.current = false;
    setExporting(true);
    setPercent(0);
    setStatusText('正在启动导出会话...');

    try {
      const session = await ipcClient.startExportSession({
        projectFilePath,
        outputPath,
        width: EXPORT_WIDTH,
        height: EXPORT_HEIGHT,
        fps,
        format: 'mp4_h264',
        totalFrames,
        clips: project.clips,
        audioMix: project.audioMix,
      });

      if (cancelledRef.current) {
        await ipcClient.cancelExportSession({ exportId: session.exportId }).catch(() => {});
        return;
      }

      exportIdRef.current = session.exportId;
      setEncoderName(session.selectedEncoder);
      setStatusText('正在后台流式解码并渲染帧流...');

      await new Promise<void>((resolve, reject) => {
        const worker = new Worker(new URL('../renderer/exportWorker.ts', import.meta.url), {
          type: 'module',
        });
        workerRef.current = worker;
        workerRejectRef.current = reject;

        worker.onmessage = (event: MessageEvent<ExportWorkerEvent>) => {
          const msg = event.data;
          if (msg.cmd === 'FRAMES_DONE') {
            workerRejectRef.current = null;
            terminateWorker(false);
            resolve();
          } else if (msg.cmd === 'ERROR') {
            workerRejectRef.current = null;
            terminateWorker(false);
            reject(new Error(msg.message));
          }
        };

        worker.onerror = (event: ErrorEvent) => {
          workerRejectRef.current = null;
          terminateWorker(false);
          reject(new Error(event.message || '导出渲染 Worker 异常中止'));
        };

        const startMsg: ExportWorkerCommand = {
          cmd: 'START',
          port: session.frameStreamPort,
          authToken: session.authToken,
          width: EXPORT_WIDTH,
          height: EXPORT_HEIGHT,
          decodeWidth: session.decodeWidth,
          decodeHeight: session.decodeHeight,
          fps,
          totalFrames,
          project,
          pointerTrack,
        };
        worker.postMessage(startMsg);
      });

      if (cancelledRef.current) {
        return;
      }

      setStatusText('正在封装成片...');
      const finished = await ipcClient.finishExportSession({ exportId: session.exportId });
      exportIdRef.current = null;
      setPercent(100);
      setExporting(false);
      onComplete(finished.outputPath, returnToRecorder);
    } catch (err) {
      if (cancelledRef.current) {
        return;
      }
      const id = exportIdRef.current;
      if (id) {
        exportIdRef.current = null;
        await ipcClient.cancelExportSession({ exportId: id }).catch(() => {});
      }
      setErrorText(getErrorMessage(err));
      setExporting(false);
    } finally {
      terminateWorker(false);
    }
  };

  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-label="导出视频">
      <div className="modal-card">
        <h2 className="modal-title">导出视频</h2>

        <div className="modal-field">
          <span>格式</span>
          <span className="font-mono">MP4 · H.264</span>
        </div>

        <div className="modal-field">
          <span>分辨率</span>
          <span className="font-mono">1920 × 1080 (1080p)</span>
        </div>

        <div className="modal-field">
          <label htmlFor="export-fps-select">帧率</label>
          <select
            id="export-fps-select"
            className="recorder-select"
            style={{ flex: '0 0 120px' }}
            value={fps}
            disabled={exporting}
            onChange={(e) => setFps(Number(e.target.value) === 30 ? 30 : 60)}
          >
            <option value={60}>60 FPS</option>
            <option value={30}>30 FPS</option>
          </select>
        </div>

        <div className="modal-field">
          <label htmlFor="export-return-recorder">导出完成后返回录制</label>
          <input
            id="export-return-recorder"
            type="checkbox"
            checked={returnToRecorder}
            disabled={exporting}
            onChange={(e) => setReturnToRecorder(e.target.checked)}
          />
        </div>

        {encoderName ? (
          <div className="modal-field">
            <span>编码器</span>
            <span className="font-mono">{encoderName}</span>
          </div>
        ) : null}

        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <div className="modal-progress-track">
            <div className="modal-progress-fill" style={{ width: `${percent}%` }} />
          </div>
          <span style={{ fontSize: 11, color: 'var(--text-secondary)' }} className="tabular-nums">
            {statusText}
          </span>
        </div>

        {errorText ? <div className="recorder-error">{errorText}</div> : null}

        <div className="modal-actions">
          {exporting ? (
            <button type="button" className="recorder-btn-record" onClick={() => void handleCancel()}>
              取消导出
            </button>
          ) : (
            <>
              <button type="button" className="recorder-btn" onClick={onClose}>
                关闭
              </button>
              <button
                type="button"
                className="recorder-btn-primary"
                onClick={() => void handleStartExport()}
              >
                开始导出
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

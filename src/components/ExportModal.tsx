import { useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { save } from '@tauri-apps/plugin-dialog';
import { TimelineMap } from '../core/timelineOps';
import type {
  AppEventMap,
  AspectRatioPreset,
  ExportFormat,
  ExportResolution,
  HardwareEncoderReport,
  PointerTrackFile,
  ProjectSchema,
} from '../core/types';
import type { ExportWorkerCommand, ExportWorkerEvent } from '../renderer/exportWorker';
import { ipcClient } from '../store/ipcClient';

const RESOLUTION_MATRIX: Record<ExportResolution, Record<AspectRatioPreset, [number, number]>> = {
  '1080p': {
    '16:9': [1920, 1080],
    '9:16': [1080, 1920],
    '1:1': [1080, 1080],
    '4:3': [1440, 1080],
  },
  '2k': {
    '16:9': [2560, 1440],
    '9:16': [1440, 2560],
    '1:1': [1440, 1440],
    '4:3': [1920, 1440],
  },
  '4k': {
    '16:9': [3840, 2160],
    '9:16': [2160, 3840],
    '1:1': [2160, 2160],
    '4:3': [2880, 2160],
  },
};

const RESOLUTION_LABELS: Record<ExportResolution, string> = {
  '1080p': '1080p',
  '2k': '2K QHD',
  '4k': '4K UHD',
};

function resolveExportDimensions(
  resolution: ExportResolution,
  aspectRatio: AspectRatioPreset,
): { width: number; height: number } {
  const [width, height] = RESOLUTION_MATRIX[resolution][aspectRatio];
  return { width, height };
}

export interface ExportModalProps {
  projectFilePath: string;
  project: ProjectSchema;
  videoUrl: string;
  pointerTrack: PointerTrackFile | null;
  onClose: () => void;
  onComplete: (outputPath: string, returnToRecorder: boolean) => void;
}

function getErrorMessage(err: unknown): string {
  if (err && typeof err === 'object') {
    const code = 'code' in err ? String((err as { code: unknown }).code) : '';
    const message = 'message' in err ? String((err as { message: unknown }).message) : '';
    if (code === 'OUTPUT_FILE_LOCKED') {
      return '目标文件正被其他程序占用，请关闭占用程序或另存为新文件名';
    }
    if (message) {
      return message;
    }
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
  const hasAnyAudio = project.sourceMedia.hasSystemAudio || project.sourceMedia.hasMicAudio;
  const aspectRatio = project.appearance.aspectRatio;
  const initialFormat: ExportFormat =
    !hasAnyAudio && project.exportPreset.format === 'm4a_audio'
      ? 'mp4_h264'
      : project.exportPreset.format;

  const [format, setFormat] = useState<ExportFormat>(initialFormat);
  const [resolution, setResolution] = useState<ExportResolution>(project.exportPreset.resolution);
  const [fps, setFps] = useState<30 | 60>(project.exportPreset.fps);
  const [returnToRecorder, setReturnToRecorder] = useState(true);
  const [exporting, setExporting] = useState(false);
  const [percent, setPercent] = useState(0);
  const [encoderName, setEncoderName] = useState<string>('');
  const [probeReport, setProbeReport] = useState<HardwareEncoderReport | null>(null);
  const [probeError, setProbeError] = useState<string | null>(null);
  const [statusText, setStatusText] = useState<string>('就绪');
  const [fallbackNotice, setFallbackNotice] = useState<string | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);

  const isAudioOnly = format === 'm4a_audio';
  const hevcUnavailable =
    format === 'mp4_hevc' && probeReport !== null && probeReport.preferredHevc.trim() === '';
  const { width: exportWidth, height: exportHeight } = resolveExportDimensions(
    resolution,
    aspectRatio,
  );

  const exportIdRef = useRef<string | null>(null);
  const initialEncoderRef = useRef<string>('');
  const cancelledRef = useRef<boolean>(false);
  const cancellingRef = useRef<boolean>(false);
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
      if (!exportIdRef.current || event.payload.exportId !== exportIdRef.current) {
        return;
      }
      setPercent(Math.round(event.payload.percent));
      setEncoderName(event.payload.activeEncoder);
      const isSoftwareFallback =
        initialEncoderRef.current !== '' &&
        event.payload.activeEncoder !== initialEncoderRef.current &&
        (event.payload.activeEncoder === 'libx264' || event.payload.activeEncoder === 'libx265');
      if (isSoftwareFallback) {
        setFallbackNotice(
          `硬件编码不可用，已自动切换为软件编码（${event.payload.activeEncoder}）`,
        );
      }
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
    void ipcClient
      .probeHardwareEncoders()
      .then((report) => {
        if (active) {
          setProbeReport(report);
        }
      })
      .catch((err) => {
        if (active) {
          setProbeError(getErrorMessage(err));
        }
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
    if (cancellingRef.current) {
      return;
    }
    cancellingRef.current = true;
    cancelledRef.current = true;
    setStatusText('正在取消导出...');
    terminateWorker(true);
    const id = exportIdRef.current;
    if (id) {
      exportIdRef.current = null;
      await ipcClient.cancelExportSession({ exportId: id }).catch(() => {});
    }
    cancellingRef.current = false;
    setExporting(false);
    setEncoderName('');
    setStatusText('导出已取消');
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        if (exporting) {
          void handleCancel();
        } else {
          onClose();
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [exporting, onClose]);

  const handleStartExport = async () => {
    if (isAudioOnly && !hasAnyAudio) {
      setErrorText('当前工程不包含系统音或麦克风音轨，无法导出仅音频 M4A');
      return;
    }
    setErrorText(null);
    const ext = isAudioOnly ? 'm4a' : 'mp4';
    const filterName = isAudioOnly ? 'M4A 音频' : 'MP4 视频';
    const outputPath = await save({
      defaultPath: `${project.title || 'export'}.${ext}`,
      filters: [{ name: filterName, extensions: [ext] }],
    });
    if (!outputPath) {
      return;
    }

    const timelineMap = new TimelineMap(project.clips);
    const totalFrames = isAudioOnly ? 0 : Math.max(1, Math.ceil(timelineMap.totalDuration * fps));
    cancelledRef.current = false;
    initialEncoderRef.current = '';
    setExporting(true);
    setPercent(0);
    setEncoderName('');
    setFallbackNotice(null);
    setStatusText(isAudioOnly ? '正在后台混音并导出 M4A 音频...' : '正在启动导出会话...');

    try {
      const session = await ipcClient.startExportSession({
        projectFilePath,
        outputPath,
        width: exportWidth,
        height: exportHeight,
        fps,
        format,
        totalFrames,
        clips: project.clips,
        audioMix: project.audioMix,
      });

      if (cancelledRef.current) {
        await ipcClient.cancelExportSession({ exportId: session.exportId }).catch(() => {});
        return;
      }

      exportIdRef.current = session.exportId;
      initialEncoderRef.current = session.selectedEncoder;
      setEncoderName(session.selectedEncoder);

      if (!isAudioOnly) {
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
            width: exportWidth,
            height: exportHeight,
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
      }

      setStatusText(isAudioOnly ? '正在封装 M4A 音频...' : '正在封装成片...');
      const finished = await ipcClient.finishExportSession({ exportId: session.exportId });
      if (cancelledRef.current) {
        return;
      }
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
          <label htmlFor="export-format-select">格式</label>
          <select
            id="export-format-select"
            className="recorder-select"
            style={{ flex: '0 0 180px' }}
            value={format}
            disabled={exporting}
            onChange={(e) => {
              const next = e.target.value as ExportFormat;
              setFormat(next);
              setEncoderName('');
              setErrorText(null);
            }}
          >
            <option value="mp4_h264">MP4 · H.264</option>
            <option value="mp4_hevc">MP4 · HEVC (hvc1)</option>
            <option value="m4a_audio" disabled={!hasAnyAudio}>
              {hasAnyAudio ? '仅音频 M4A (256kbps)' : '仅音频 M4A（无音轨）'}
            </option>
          </select>
        </div>

        <div className="modal-field">
          <label htmlFor="export-resolution-select">分辨率 ({aspectRatio})</label>
          <select
            id="export-resolution-select"
            className="recorder-select"
            style={{ flex: '0 0 180px' }}
            value={resolution}
            disabled={exporting || isAudioOnly}
            onChange={(e) => setResolution(e.target.value as ExportResolution)}
          >
            {(['1080p', '2k', '4k'] as const).map((res) => {
              const { width, height } = resolveExportDimensions(res, aspectRatio);
              return (
                <option key={res} value={res}>
                  {width} × {height} ({RESOLUTION_LABELS[res]})
                </option>
              );
            })}
          </select>
        </div>

        <div className="modal-field">
          <label htmlFor="export-fps-select">帧率</label>
          <select
            id="export-fps-select"
            className="recorder-select"
            style={{ flex: '0 0 180px' }}
            value={fps}
            disabled={exporting || isAudioOnly}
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

        <div className="modal-field">
          <span>编码器</span>
          <span className="font-mono" style={{ fontSize: 11, textAlign: 'right' }}>
            {encoderName
              ? encoderName
              : probeReport
                ? isAudioOnly
                  ? 'aac (256kbps)'
                  : format === 'mp4_hevc'
                    ? probeReport.preferredHevc || '未检测到 HEVC 编码器'
                    : probeReport.preferredH264 || '未检测到 H.264 编码器'
                : probeError
                  ? '探测失败'
                  : '正在探测硬件编码器...'}
          </span>
        </div>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <div className="modal-progress-track">
            <div className="modal-progress-fill" style={{ width: `${percent}%` }} />
          </div>
          <span style={{ fontSize: 11, color: 'var(--text-secondary)' }} className="tabular-nums">
            {statusText}
          </span>
          {fallbackNotice ? (
            <div className="recorder-hotkey-warn" role="status">
              {fallbackNotice}
            </div>
          ) : null}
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
                disabled={hevcUnavailable || (isAudioOnly && !hasAnyAudio)}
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

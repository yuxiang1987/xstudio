import { useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { save } from '@tauri-apps/plugin-dialog';
import { TimelineMap } from '../core/timelineOps';
import type {
  AppEventMap,
  ExportFormat,
  ExportResolution,
  HardwareEncoderReport,
  PointerTrackFile,
  ProjectSchema,
} from '../core/types';
import type { ExportWorkerCommand, ExportWorkerEvent } from '../renderer/exportWorker';
import {
  resolveExportDimensions,
  resolveGifExportDimensions,
  type GifResolution,
} from '../core/canvasLayout';
import { ipcClient } from '../store/ipcClient';

type ExportTargetType = 'mp4' | 'gif';
type GifFps = 10 | 15 | 20 | 25;

const RESOLUTION_LABELS: Record<ExportResolution, string> = {
  '1080p': '1080p',
  '2k': '2K QHD',
  '4k': '4K UHD',
};

const GIF_RESOLUTION_LABELS: Record<GifResolution, string> = {
  '480p': '480p 轻量',
  '720p': '720p 推荐',
  '1080p': '1080p 高清',
};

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
  const aspectRatio = project.appearance.aspectRatio;
  const initialMp4Codec: 'mp4_h264' | 'mp4_hevc' =
    project.exportPreset.format === 'mp4_hevc' ? 'mp4_hevc' : 'mp4_h264';

  const [targetType, setTargetType] = useState<ExportTargetType>('mp4');
  const [mp4Codec, setMp4Codec] = useState<'mp4_h264' | 'mp4_hevc'>(initialMp4Codec);
  const [resolution, setResolution] = useState<ExportResolution>(project.exportPreset.resolution);
  const [fps, setFps] = useState<30 | 60>(project.exportPreset.fps);
  const [gifResolution, setGifResolution] = useState<GifResolution>('720p');
  const [gifFps, setGifFps] = useState<GifFps>(15);
  const [returnToRecorder, setReturnToRecorder] = useState(true);
  const [exporting, setExporting] = useState(false);
  const [percent, setPercent] = useState(0);
  const [encoderName, setEncoderName] = useState<string>('');
  const [probeReport, setProbeReport] = useState<HardwareEncoderReport | null>(null);
  const [probeError, setProbeError] = useState<string | null>(null);
  const [statusText, setStatusText] = useState<string>('就绪');
  const [fallbackNotice, setFallbackNotice] = useState<string | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);

  const isGif = targetType === 'gif';
  const format: ExportFormat = isGif ? 'gif' : mp4Codec;
  const hevcUnavailable =
    format === 'mp4_hevc' && probeReport !== null && probeReport.preferredHevc.trim() === '';
  const sourceDims = {
    width: project.sourceMedia.width,
    height: project.sourceMedia.height,
  };
  const { width: exportWidth, height: exportHeight } = isGif
    ? resolveGifExportDimensions(gifResolution, aspectRatio, sourceDims)
    : resolveExportDimensions(resolution, aspectRatio, sourceDims);
  const activeFps = isGif ? gifFps : fps;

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
      const isGifProgress = event.payload.activeEncoder.startsWith('gif');
      const isSoftwareFallback =
        !isGifProgress &&
        initialEncoderRef.current !== '' &&
        event.payload.activeEncoder !== initialEncoderRef.current &&
        (event.payload.activeEncoder === 'libx264' || event.payload.activeEncoder === 'libx265');
      if (isSoftwareFallback) {
        setFallbackNotice(
          `硬件编码不可用，已自动切换为软件编码（${event.payload.activeEncoder}）`,
        );
      }
      if (event.payload.activeEncoder === 'gif (palettegen)') {
        setStatusText('正在生成 GIF 256 色调色板...');
      } else if (event.payload.activeEncoder === 'gif (paletteuse)') {
        setStatusText('正在编码 GIF 动图...');
      } else {
        setStatusText(
          `已编码 ${event.payload.encodedFrames} / ${event.payload.totalFrames} 帧 (${event.payload.speedFps.toFixed(1)} FPS)`,
        );
      }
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
    setErrorText(null);
    const ext = isGif ? 'gif' : 'mp4';
    const filterName = isGif ? 'GIF 动图' : 'MP4 视频';
    const outputPath = await save({
      defaultPath: `${project.title || 'export'}.${ext}`,
      filters: [{ name: filterName, extensions: [ext] }],
    });
    if (!outputPath) {
      return;
    }

    const timelineMap = new TimelineMap(project.clips);
    const totalFrames = Math.max(1, Math.ceil(timelineMap.totalDuration * activeFps));
    cancelledRef.current = false;
    initialEncoderRef.current = '';
    setExporting(true);
    setPercent(0);
    setEncoderName('');
    setFallbackNotice(null);
    setStatusText(isGif ? '正在启动 GIF 导出会话...' : '正在启动导出会话...');

    try {
      const session = await ipcClient.startExportSession({
        projectFilePath,
        outputPath,
        width: exportWidth,
        height: exportHeight,
        fps: activeFps,
        format,
        totalFrames,
        clips: project.clips,
        audioMix: project.audioMix,
        appearance: project.appearance,
        cursor: project.cursor,
        zooms: project.zooms,
        useNativeGpu: true,
      });

      if (cancelledRef.current) {
        await ipcClient.cancelExportSession({ exportId: session.exportId }).catch(() => {});
        return;
      }

      exportIdRef.current = session.exportId;
      initialEncoderRef.current = session.selectedEncoder;
      setEncoderName(session.selectedEncoder);

      if (session.frameStreamPort > 0) {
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
            fps: activeFps,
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

      setStatusText(
        isGif
          ? '正在合成帧流并生成 GIF 动图...'
          : session.frameStreamPort === 0
            ? '正在 GPU 加速合成并导出...'
            : '正在封装成片...',
      );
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
        <h2 className="modal-title">导出</h2>

        <div className="modal-format-tabs" role="radiogroup" aria-label="选择导出格式">
          {(
            [
              { id: 'mp4', label: 'MP4 视频' },
              { id: 'gif', label: 'GIF 动图' },
            ] as const
          ).map((item) => (
            <button
              key={item.id}
              type="button"
              role="radio"
              aria-checked={targetType === item.id}
              className="modal-format-tab"
              data-active={targetType === item.id}
              disabled={exporting}
              onClick={() => {
                setTargetType(item.id);
                setEncoderName('');
                setFallbackNotice(null);
                setErrorText(null);
              }}
            >
              {item.label}
            </button>
          ))}
        </div>

        {targetType === 'mp4' ? (
          <>
            <div className="modal-field">
              <label htmlFor="export-codec-select">视频编码</label>
              <select
                id="export-codec-select"
                className="recorder-select"
                style={{ flex: '0 0 180px' }}
                value={mp4Codec}
                disabled={exporting}
                onChange={(e) => {
                  setMp4Codec(e.target.value as 'mp4_h264' | 'mp4_hevc');
                  setEncoderName('');
                  setErrorText(null);
                }}
              >
                <option value="mp4_h264">H.264 (兼容性最佳)</option>
                <option value="mp4_hevc">HEVC (hvc1)</option>
              </select>
            </div>

            <div className="modal-field">
              <label htmlFor="export-resolution-select">分辨率 ({aspectRatio})</label>
              <select
                id="export-resolution-select"
                className="recorder-select"
                style={{ flex: '0 0 180px' }}
                value={resolution}
                disabled={exporting}
                onChange={(e) => setResolution(e.target.value as ExportResolution)}
              >
                {(['1080p', '2k', '4k'] as const).map((res) => {
                  const { width, height } = resolveExportDimensions(res, aspectRatio, sourceDims);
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
                disabled={exporting}
                onChange={(e) => setFps(Number(e.target.value) === 30 ? 30 : 60)}
              >
                <option value={60}>60 FPS</option>
                <option value={30}>30 FPS</option>
              </select>
            </div>
          </>
        ) : null}

        {targetType === 'gif' ? (
          <>
            <div className="modal-field">
              <label htmlFor="export-gif-resolution-select">尺寸 ({aspectRatio})</label>
              <select
                id="export-gif-resolution-select"
                className="recorder-select"
                style={{ flex: '0 0 180px' }}
                value={gifResolution}
                disabled={exporting}
                onChange={(e) => setGifResolution(e.target.value as GifResolution)}
              >
                {(['480p', '720p', '1080p'] as const).map((res) => {
                  const { width, height } = resolveGifExportDimensions(
                    res,
                    aspectRatio,
                    sourceDims,
                  );
                  return (
                    <option key={res} value={res}>
                      {width} × {height} ({GIF_RESOLUTION_LABELS[res]})
                    </option>
                  );
                })}
              </select>
            </div>

            <div className="modal-field">
              <label htmlFor="export-gif-fps-select">帧率</label>
              <select
                id="export-gif-fps-select"
                className="recorder-select"
                style={{ flex: '0 0 180px' }}
                value={gifFps}
                disabled={exporting}
                onChange={(e) => setGifFps(Number(e.target.value) as GifFps)}
              >
                <option value={10}>10 FPS (体积最小)</option>
                <option value={15}>15 FPS (推荐)</option>
                <option value={20}>20 FPS (较流畅)</option>
                <option value={25}>25 FPS (最流畅)</option>
              </select>
            </div>
          </>
        ) : null}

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
              : isGif
                ? 'gif (palettegen · 无限循环)'
                : probeReport
                  ? format === 'mp4_hevc'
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
                disabled={hevcUnavailable}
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

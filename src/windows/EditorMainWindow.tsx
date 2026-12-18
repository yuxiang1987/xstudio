import { useCallback, useEffect, useLayoutEffect, useMemo, useRef } from 'react';
import { convertFileSrc } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { open } from '@tauri-apps/plugin-dialog';
import { ExportModal } from '../components/ExportModal';
import { planAutoZooms } from '../core/autoZoomPlanner';
import {
  ASPECT_RATIO_TRANSITION_MS,
  type CanvasDimensions,
  getPreviewCanvasDimensions,
  interpolateCanvasDimensions,
} from '../core/canvasLayout';
import { PointerTrackEngine } from '../core/pointerTrack';
import {
  computeZoomAnchorScrollLeft,
  snapTimelineTime,
  TimelineMap,
} from '../core/timelineOps';
import type { AppEventMap, ProjectSchema } from '../core/types';
import { evaluateZoomState } from '../core/zoomInterpolator';
import { renderCompositeFrame } from '../renderer/compositeRenderer';
import {
  addZoomAction,
  beginProjectTransaction,
  commitProjectTransaction,
  deleteSelectedAction,
  getEditorState,
  redoAction,
  setIsExportOpen,
  setIsPlaying,
  setLoadedProject,
  setPxPerSec,
  setSelection,
  setTool,
  showToast,
  splitClipAction,
  toggleSnap,
  undoAction,
  updateProjectLive,
  useEditorStore,
} from '../store/editorStore';
import { ipcClient } from '../store/ipcClient';

const ASSET_PREFIX = 'asset://localhost/';

function resolveWebviewAssetUrl(url: string): string {
  if (!url.startsWith(ASSET_PREFIX)) {
    return url;
  }
  return convertFileSrc(decodeURIComponent(url.slice(ASSET_PREFIX.length)));
}

function formatTimecode(sec: number): string {
  const safe = Math.max(0, sec);
  const mins = Math.floor(safe / 60);
  const secs = Math.floor(safe % 60);
  const hundredths = Math.floor((safe - Math.floor(safe)) * 100);
  return `${String(mins).padStart(2, '0')}:${String(secs).padStart(2, '0')}.${String(hundredths).padStart(2, '0')}`;
}

function getErrorMessage(err: unknown): string {
  if (err && typeof err === 'object' && 'message' in err) {
    return String((err as { message: unknown }).message);
  }
  return String(err);
}

export function EditorMainWindow() {
  const projectFilePath = useEditorStore((s) => s.projectFilePath);
  const project = useEditorStore((s) => s.project);
  const assetUrls = useEditorStore((s) => s.assetUrls);
  const pointerTrack = useEditorStore((s) => s.pointerTrack);
  const tool = useEditorStore((s) => s.tool);
  const selection = useEditorStore((s) => s.selection);
  const pxPerSec = useEditorStore((s) => s.pxPerSec);
  const snapEnabled = useEditorStore((s) => s.snapEnabled);
  const isPlaying = useEditorStore((s) => s.isPlaying);
  const isExportOpen = useEditorStore((s) => s.isExportOpen);
  const canUndo = useEditorStore((s) => s.canUndo);
  const canRedo = useEditorStore((s) => s.canRedo);
  const toast = useEditorStore((s) => s.toast);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const playheadRef = useRef<HTMLDivElement | null>(null);
  const timecodeRef = useRef<HTMLSpanElement | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const tracksRef = useRef<HTMLDivElement | null>(null);

  const currentTimeRef = useRef<number>(0);
  const lastFrameAtRef = useRef<number>(0);
  const lastTimecodeAtRef = useRef<number>(0);
  const timelineMapRef = useRef<TimelineMap>(new TimelineMap([]));
  const pointerEngineRef = useRef<PointerTrackEngine | null>(null);
  const pxPerSecRef = useRef<number>(pxPerSec);
  const pendingScrollLeftRef = useRef<number | null>(null);
  const returnTimerRef = useRef<number | null>(null);
  const aspectRafRef = useRef<number | null>(null);
  const canvasSizeRef = useRef<CanvasDimensions>(getPreviewCanvasDimensions('16:9'));
  const canvasInitializedRef = useRef<boolean>(false);
  const hasProject = project !== null;

  const timelineMap = useMemo(
    () => new TimelineMap(project?.clips ?? []),
    [project?.clips],
  );

  useEffect(() => {
    timelineMapRef.current = timelineMap;
    if (currentTimeRef.current > timelineMap.totalDuration) {
      currentTimeRef.current = timelineMap.totalDuration;
    }
  }, [timelineMap]);

  useLayoutEffect(() => {
    pxPerSecRef.current = pxPerSec;
    if (playheadRef.current) {
      playheadRef.current.style.transform = `translateX(${currentTimeRef.current * pxPerSec}px)`;
    }
    if (pendingScrollLeftRef.current !== null && scrollRef.current) {
      scrollRef.current.scrollLeft = pendingScrollLeftRef.current;
      pendingScrollLeftRef.current = null;
    }
  }, [pxPerSec]);

  useEffect(() => {
    pointerEngineRef.current = pointerTrack ? new PointerTrackEngine(pointerTrack) : null;
  }, [pointerTrack]);

  useEffect(() => {
    return () => {
      if (returnTimerRef.current !== null) {
        window.clearTimeout(returnTimerRef.current);
        returnTimerRef.current = null;
      }
    };
  }, []);

  const persistProject = useCallback((next: ProjectSchema | null) => {
    const path = getEditorState().projectFilePath;
    if (!next || !path) return;
    void ipcClient.saveProject({ projectFilePath: path, project: next }).catch((err) => {
      showToast(`保存工程失败: ${getErrorMessage(err)}`);
    });
  }, []);

  const syncPlayheadDom = useCallback((time: number, forceTimecode = false) => {
    if (playheadRef.current) {
      playheadRef.current.style.transform = `translateX(${time * pxPerSecRef.current}px)`;
    }
    const now = performance.now();
    if (timecodeRef.current && (forceTimecode || now - lastTimecodeAtRef.current >= 66)) {
      lastTimecodeAtRef.current = now;
      const total = timelineMapRef.current.totalDuration;
      timecodeRef.current.textContent = `${formatTimecode(time)} / ${formatTimecode(total)}`;
    }
  }, []);

  const renderAtTime = useCallback((outputTime: number) => {
    const canvas = canvasRef.current;
    const currentProject = getEditorState().project;
    if (!canvas || !currentProject) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const mapped = timelineMapRef.current.outputToSource(outputTime);
    const sourceTime = mapped ? mapped.sourceTime : 0;
    const video = videoRef.current;
    const frameSource = video && video.readyState >= 2 ? video : null;

    const pointerEval = pointerEngineRef.current
      ? pointerEngineRef.current.evaluate(sourceTime, currentProject.cursor)
      : null;
    const zoomState = evaluateZoomState(
      currentProject.zooms,
      outputTime,
      pointerEval?.position ?? null,
    );

    renderCompositeFrame(ctx, frameSource, {
      width: canvas.width,
      height: canvas.height,
      sourceWidth: currentProject.sourceMedia.width || canvas.width,
      sourceHeight: currentProject.sourceMedia.height || canvas.height,
      appearance: currentProject.appearance,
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
            style: currentProject.cursor.style,
            scale: currentProject.cursor.scale,
            cursorKind: pointerEval.cursorKind,
          }
        : null,
    });
  }, []);

  const seekToOutputTime = useCallback(
    (outputTime: number) => {
      const total = timelineMapRef.current.totalDuration;
      const clamped = Math.min(Math.max(0, outputTime), total);
      currentTimeRef.current = clamped;
      syncPlayheadDom(clamped, true);

      const mapped = timelineMapRef.current.outputToSource(clamped);
      const video = videoRef.current;
      if (video && mapped && Math.abs(video.currentTime - mapped.sourceTime) > 0.02) {
        video.currentTime = mapped.sourceTime;
      }
      renderAtTime(clamped);
    },
    [renderAtTime, syncPlayheadDom],
  );

  const aspectRatio = project?.appearance.aspectRatio ?? '16:9';
  const hasCanvas = project !== null && assetUrls !== null;

  // Smoothly interpolate preview logical (W, H) over 220ms when aspect ratio changes (skip if reduced motion).
  useEffect(() => {
    if (!hasCanvas) {
      if (aspectRafRef.current !== null) {
        window.cancelAnimationFrame(aspectRafRef.current);
        aspectRafRef.current = null;
      }
      canvasInitializedRef.current = false;
      return;
    }

    const canvas = canvasRef.current;
    if (!canvas) {
      return;
    }

    const target = getPreviewCanvasDimensions(aspectRatio);
    const applySize = (dims: CanvasDimensions) => {
      canvasSizeRef.current = dims;
      if (canvas.width !== dims.width) {
        canvas.width = dims.width;
      }
      if (canvas.height !== dims.height) {
        canvas.height = dims.height;
      }
      renderAtTime(currentTimeRef.current);
    };

    const reducedMotion =
      typeof window !== 'undefined' &&
      typeof window.matchMedia === 'function' &&
      window.matchMedia('(prefers-reduced-motion: reduce)').matches;

    if (!canvasInitializedRef.current || reducedMotion) {
      canvasInitializedRef.current = true;
      applySize(target);
      return;
    }

    const from = { ...canvasSizeRef.current };
    if (from.width === target.width && from.height === target.height) {
      return;
    }

    const startAt = performance.now();
    const tick = (now: number) => {
      const elapsed = now - startAt;
      const next = interpolateCanvasDimensions(from, target, elapsed, ASPECT_RATIO_TRANSITION_MS);
      if (next.width !== canvasSizeRef.current.width || next.height !== canvasSizeRef.current.height) {
        applySize(next);
      }
      if (elapsed < ASPECT_RATIO_TRANSITION_MS) {
        aspectRafRef.current = window.requestAnimationFrame(tick);
      } else {
        aspectRafRef.current = null;
      }
    };

    aspectRafRef.current = window.requestAnimationFrame(tick);
    return () => {
      if (aspectRafRef.current !== null) {
        window.cancelAnimationFrame(aspectRafRef.current);
        aspectRafRef.current = null;
      }
    };
  }, [aspectRatio, hasCanvas, renderAtTime]);

  // Re-render current frame whenever project appearance/clips/zooms change.
  useEffect(() => {
    if (!project) return;
    syncPlayheadDom(currentTimeRef.current, true);
    renderAtTime(currentTimeRef.current);
  }, [project, renderAtTime, syncPlayheadDom]);

  // Independent 60 FPS playback loop (zero React re-renders per frame).
  useEffect(() => {
    if (!isPlaying || !hasProject) {
      return;
    }
    let rafId = 0;
    lastFrameAtRef.current = performance.now();

    const step = (now: number) => {
      const dt = Math.min(0.1, (now - lastFrameAtRef.current) / 1000);
      lastFrameAtRef.current = now;

      const total = timelineMapRef.current.totalDuration;
      let nextTime = currentTimeRef.current + dt;
      if (nextTime >= total) {
        nextTime = total;
        currentTimeRef.current = nextTime;
        syncPlayheadDom(nextTime, true);
        renderAtTime(nextTime);
        setIsPlaying(false);
        return;
      }

      currentTimeRef.current = nextTime;
      const mapped = timelineMapRef.current.outputToSource(nextTime);
      const video = videoRef.current;
      if (video && mapped && !video.seeking && Math.abs(video.currentTime - mapped.sourceTime) > 0.08) {
        video.currentTime = mapped.sourceTime;
      }

      syncPlayheadDom(nextTime, false);
      renderAtTime(nextTime);
      rafId = window.requestAnimationFrame(step);
    };

    const video = videoRef.current;
    const mapped = timelineMapRef.current.outputToSource(currentTimeRef.current);
    if (video && mapped) {
      if (Math.abs(video.currentTime - mapped.sourceTime) > 0.05) {
        video.currentTime = mapped.sourceTime;
      }
      void video.play().catch(() => {});
    }

    rafId = window.requestAnimationFrame(step);
    return () => {
      window.cancelAnimationFrame(rafId);
      videoRef.current?.pause();
    };
  }, [isPlaying, hasProject, renderAtTime, syncPlayheadDom]);

  const openProjectByPath = useCallback(
    async (filePath: string, autoPlanZoom: boolean) => {
      try {
        const [loaded, track] = await Promise.all([
          ipcClient.loadProject({ projectFilePath: filePath }),
          ipcClient.loadPointerTrack({ projectFilePath: filePath }).catch(() => null),
        ]);

        let nextProject = loaded.project;
        if (autoPlanZoom && track) {
          const zooms = planAutoZooms(track, nextProject.clips);
          nextProject = { ...nextProject, zooms };
          await ipcClient.saveProject({ projectFilePath: filePath, project: nextProject }).catch(() => {});
          showToast(zooms.length > 0 ? `已自动生成 ${zooms.length} 个运镜缩放块` : '未检测到有效点击，未生成缩放块');
        }

        currentTimeRef.current = 0;
        const resolvedAssetUrls = {
          videoUrl: resolveWebviewAssetUrl(loaded.assetUrls.videoUrl),
          systemAudioUrl: loaded.assetUrls.systemAudioUrl
            ? resolveWebviewAssetUrl(loaded.assetUrls.systemAudioUrl)
            : null,
          micAudioUrl: loaded.assetUrls.micAudioUrl
            ? resolveWebviewAssetUrl(loaded.assetUrls.micAudioUrl)
            : null,
          waveformUrl: loaded.assetUrls.waveformUrl
            ? resolveWebviewAssetUrl(loaded.assetUrls.waveformUrl)
            : null,
        };
        setLoadedProject(filePath, nextProject, resolvedAssetUrls, track);
      } catch (err) {
        showToast(`打开工程失败: ${getErrorMessage(err)}`);
      }
    },
    [],
  );

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    void listen<AppEventMap['editor://open-project']>('editor://open-project', (event) => {
      if (!active) return;
      void openProjectByPath(event.payload.projectFilePath, event.payload.autoPlanZoom);
    }).then((fn) => {
      if (!active) {
        fn();
        return;
      }
      unlisten = fn;
    }).catch((err) => {
      if (active) {
        showToast(`事件监听注册失败: ${getErrorMessage(err)}`);
      }
    });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [openProjectByPath]);

  const handleOpenDialog = async () => {
    try {
      const selected = await open({
        multiple: false,
        filters: [{ name: 'XStudio 工程', extensions: ['xsc'] }],
      });
      if (typeof selected === 'string') {
        await openProjectByPath(selected, false);
      }
    } catch (err) {
      console.error('[editor] open dialog failed:', err);
      showToast(`打开文件对话框失败: ${getErrorMessage(err)}`, 4000);
    }
  };

  const handleBackToRecorder = async () => {
    if (returnTimerRef.current !== null) {
      window.clearTimeout(returnTimerRef.current);
      returnTimerRef.current = null;
    }
    setIsPlaying(false);
    await ipcClient.switchAppWindow({ target: 'recorder' }).catch((err) => {
      showToast(getErrorMessage(err));
    });
  };

  const handleTogglePlay = useCallback(() => {
    if (!getEditorState().project) return;
    if (!getEditorState().isPlaying && currentTimeRef.current >= timelineMapRef.current.totalDuration) {
      seekToOutputTime(0);
    }
    setIsPlaying(!getEditorState().isPlaying);
  }, [seekToOutputTime]);

  const handleSplitAtPlayhead = useCallback(() => {
    const time = currentTimeRef.current;
    const seg = timelineMapRef.current.findSegmentAtOutput(time);
    if (!seg) return;
    const next = splitClipAction(seg.clipId, time);
    persistProject(next);
  }, [persistProject]);

  const handleDeleteSelected = useCallback(() => {
    const next = deleteSelectedAction();
    persistProject(next);
  }, [persistProject]);

  const handleAddZoom = useCallback(() => {
    const next = addZoomAction(currentTimeRef.current);
    persistProject(next);
  }, [persistProject]);

  const handleUndo = useCallback(() => {
    const next = undoAction();
    persistProject(next);
  }, [persistProject]);

  const handleRedo = useCallback(() => {
    const next = redoAction();
    persistProject(next);
  }, [persistProject]);

  // Global keyboard shortcuts.
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      if (target && ['INPUT', 'SELECT', 'TEXTAREA'].includes(target.tagName)) {
        return;
      }

      if (e.ctrlKey || e.metaKey) {
        const key = e.key.toLowerCase();
        if (key === 'z' && !e.shiftKey) {
          e.preventDefault();
          handleUndo();
        } else if (key === 'y' || (key === 'z' && e.shiftKey)) {
          e.preventDefault();
          handleRedo();
        }
        return;
      }

      if (e.code === 'Space') {
        e.preventDefault();
        handleTogglePlay();
      } else if (e.key.toLowerCase() === 'b') {
        e.preventDefault();
        setTool(getEditorState().tool === 'razor' ? 'select' : 'razor');
      } else if (e.key.toLowerCase() === 'v' || e.key === 'Escape') {
        setTool('select');
      } else if (e.key === 'Delete' || e.key === 'Backspace') {
        e.preventDefault();
        handleDeleteSelected();
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [handleDeleteSelected, handleRedo, handleTogglePlay, handleUndo]);

  const collectSnapAnchors = useCallback((): number[] => {
    const currentProject = getEditorState().project;
    if (!currentProject) return [0];
    const anchors = new Set<number>([0, timelineMapRef.current.totalDuration]);
    for (const seg of timelineMapRef.current.segments) {
      anchors.add(seg.outputStart);
      anchors.add(seg.outputEnd);
    }
    for (const marker of currentProject.markers) {
      anchors.add(marker.time);
    }
    for (const zoom of currentProject.zooms) {
      anchors.add(zoom.startTime);
      anchors.add(zoom.endTime);
    }
    return Array.from(anchors);
  }, []);

  const clientXToTime = useCallback(
    (clientX: number, bypassSnap: boolean): number => {
      const el = tracksRef.current;
      if (!el) return 0;
      const rect = el.getBoundingClientRect();
      const rawSec = Math.max(0, (clientX - rect.left) / pxPerSecRef.current);
      const clamped = Math.min(rawSec, timelineMapRef.current.totalDuration);
      return snapTimelineTime(
        clamped,
        collectSnapAnchors(),
        pxPerSecRef.current,
        getEditorState().snapEnabled,
        bypassSnap,
      );
    },
    [collectSnapAnchors],
  );

  const handleRulerPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!project) return;
    setIsPlaying(false);
    seekToOutputTime(clientXToTime(e.clientX, e.altKey));

    const onMove = (ev: PointerEvent) => {
      seekToOutputTime(clientXToTime(ev.clientX, ev.altKey));
    };
    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp, { once: true });
    window.addEventListener('pointercancel', onUp, { once: true });
  };

  // Explicit transaction wrapper for continuous padding slider (with window-level release fallback).
  const handlePaddingPointerDown = () => {
    beginProjectTransaction();
    const finish = () => {
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish);
      const committed = commitProjectTransaction();
      if (committed) {
        persistProject(getEditorState().project);
      }
    };
    window.addEventListener('pointerup', finish, { once: true });
    window.addEventListener('pointercancel', finish, { once: true });
  };

  const handleTimelineZoomChange = (newPxPerSec: number) => {
    const scrollEl = scrollRef.current;
    const oldPx = pxPerSecRef.current;
    if (scrollEl) {
      const playheadX = currentTimeRef.current * oldPx - scrollEl.scrollLeft;
      const anchorOffsetX =
        playheadX >= 0 && playheadX <= scrollEl.clientWidth
          ? playheadX
          : scrollEl.clientWidth / 2;
      const nextScroll = computeZoomAnchorScrollLeft(
        scrollEl.scrollLeft,
        anchorOffsetX,
        oldPx,
        newPxPerSec,
      );
      pendingScrollLeftRef.current = nextScroll;
      setPxPerSec(newPxPerSec);
    } else {
      setPxPerSec(newPxPerSec);
    }
  };

  const trackWidthPx = Math.max(600, Math.ceil(timelineMap.totalDuration * pxPerSec) + 120);
  const tickStepSec = pxPerSec >= 80 ? 1 : pxPerSec >= 48 ? 2 : 5;
  const ticks = useMemo(() => {
    const list: number[] = [];
    const maxSec = Math.ceil(timelineMap.totalDuration);
    for (let t = 0; t <= maxSec; t += tickStepSec) {
      list.push(t);
    }
    return list;
  }, [timelineMap.totalDuration, tickStepSec]);

  return (
    <main className="editor-root" data-window="editor-main">
      <header className="editor-topbar">
        <div className="editor-topbar-group">
          <button type="button" className="recorder-btn" onClick={() => void handleBackToRecorder()}>
            返回录制
          </button>
          <button type="button" className="recorder-btn" onClick={() => void handleOpenDialog()}>
            打开工程
          </button>
          <span className="editor-title">{project ? project.title : 'XStudio 编辑器'}</span>
        </div>

        <div className="editor-topbar-group">
          <button
            type="button"
            className="recorder-btn"
            disabled={!canUndo}
            onClick={handleUndo}
            title="撤销 (Ctrl+Z)"
          >
            撤销
          </button>
          <button
            type="button"
            className="recorder-btn"
            disabled={!canRedo}
            onClick={handleRedo}
            title="重做 (Ctrl+Y)"
          >
            重做
          </button>
          <button
            type="button"
            className="recorder-btn-primary"
            disabled={!project || !assetUrls}
            onClick={() => {
              setIsPlaying(false);
              setIsExportOpen(true);
            }}
          >
            导出
          </button>
        </div>
      </header>

      <section className="editor-stage">
        {project && assetUrls ? (
          <>
            <div className="editor-canvas-wrap">
              <canvas
                ref={canvasRef}
                className="editor-canvas"
              />
              <video
                ref={videoRef}
                src={assetUrls.videoUrl}
                crossOrigin="anonymous"
                muted
                playsInline
                preload="auto"
                style={{ display: 'none' }}
                onLoadedData={() => renderAtTime(currentTimeRef.current)}
                onSeeked={() => renderAtTime(currentTimeRef.current)}
                onError={(e) => {
                  const err = e.currentTarget.error;
                  showToast(`预览视频加载失败 (code=${err?.code ?? 'unknown'})`, 4000);
                }}
              />
            </div>

            <div className="editor-playback-bar">
              <button type="button" className="recorder-btn" onClick={handleTogglePlay}>
                {isPlaying ? '暂停' : '播放'}
              </button>
              <span ref={timecodeRef} className="editor-timecode font-mono">
                00:00.00 / {formatTimecode(timelineMap.totalDuration)}
              </span>
              <label className="editor-slider-field">
                <span>留白</span>
                <input
                  type="range"
                  className="editor-slider"
                  min={0}
                  max={110}
                  step={1}
                  value={project.appearance.padding}
                  onPointerDown={handlePaddingPointerDown}
                  onChange={(e) => {
                    const padding = Number(e.target.value);
                    updateProjectLive((prev) => ({
                      ...prev,
                      appearance: { ...prev.appearance, padding },
                    }));
                  }}
                />
                <span className="font-mono" style={{ minWidth: 32 }}>
                  {project.appearance.padding}px
                </span>
              </label>
            </div>
          </>
        ) : (
          <div className="editor-empty">
            <p style={{ margin: 0 }}>尚未加载工程，请先录制或打开本地 `.xsc` 工程文件。</p>
            <div className="editor-topbar-group">
              <button type="button" className="recorder-btn-primary" onClick={() => void handleOpenDialog()}>
                打开工程
              </button>
              <button type="button" className="recorder-btn" onClick={() => void handleBackToRecorder()}>
                前往录制
              </button>
            </div>
          </div>
        )}

        {toast ? (
          <div key={toast.id} className="editor-toast" role="status">
            {toast.text}
          </div>
        ) : null}
      </section>

      <section className="timeline-panel" aria-label="时间线">
        <div className="timeline-toolbar">
          <div className="editor-topbar-group">
            <button
              type="button"
              className="recorder-btn"
              data-active={tool === 'select'}
              onClick={() => setTool('select')}
            >
              选择
            </button>
            <button
              type="button"
              className="recorder-btn"
              data-active={tool === 'razor'}
              onClick={() => {
                const next = tool === 'razor' ? 'select' : 'razor';
                setTool(next);
                if (next === 'razor') {
                  showToast('已切换切割工具：请点击主视频轨片段切开，或点「播放头分段」');
                }
              }}
              title="切割工具 (B)"
            >
              切割 <kbd>B</kbd>
            </button>
            <button
              type="button"
              className="recorder-btn"
              disabled={!project}
              onClick={handleSplitAtPlayhead}
            >
              播放头分段
            </button>
            <button
              type="button"
              className="recorder-btn"
              disabled={!selection}
              onClick={handleDeleteSelected}
              title="删除选中项 (Delete)"
            >
              删除 <kbd>Del</kbd>
            </button>
            <button
              type="button"
              className="recorder-btn"
              disabled={!project}
              onClick={handleAddZoom}
            >
              + 缩放
            </button>
          </div>

          <div className="editor-topbar-group">
            <button
              type="button"
              className="recorder-btn"
              data-active={snapEnabled}
              onClick={toggleSnap}
              title="按住 Alt 拖拽可临时绕过磁吸"
            >
              磁吸
            </button>
            <label className="editor-slider-field">
              <span>缩放</span>
              <input
                type="range"
                className="editor-slider"
                min={32}
                max={110}
                step={2}
                value={pxPerSec}
                onChange={(e) => handleTimelineZoomChange(Number(e.target.value))}
              />
            </label>
          </div>
        </div>

        <div className="timeline-body">
          <div className="timeline-headers">
            <div className="timeline-header-ruler" />
            <div className="timeline-header-video">主视频</div>
            <div className="timeline-header-zoom">缩放</div>
          </div>

          <div ref={scrollRef} className="timeline-scroll">
            <div
              ref={tracksRef}
              className="timeline-tracks"
              style={{ width: trackWidthPx }}
            >
              <div className="timeline-ruler" onPointerDown={handleRulerPointerDown}>
                {ticks.map((t) => (
                  <span
                    key={t}
                    className="timeline-tick font-mono"
                    style={{ left: t * pxPerSec }}
                  >
                    {t}s
                  </span>
                ))}
              </div>

              <div className="timeline-track-video" data-tool={tool}>
                {timelineMap.segments.map((seg) => (
                  <div
                    key={seg.clipId}
                    className="timeline-clip"
                    data-selected={selection?.kind === 'clip' && selection.id === seg.clipId}
                    style={{
                      left: seg.outputStart * pxPerSec,
                      width: Math.max(4, seg.duration * pxPerSec),
                    }}
                    onClick={(e) => {
                      e.stopPropagation();
                      if (tool === 'razor') {
                        const splitTime = clientXToTime(e.clientX, e.altKey);
                        const next = splitClipAction(seg.clipId, splitTime);
                        persistProject(next);
                      } else {
                        setSelection({ kind: 'clip', id: seg.clipId });
                      }
                    }}
                  >
                    <span className="timeline-clip-label">{seg.label}</span>
                    <span className="timeline-clip-dur font-mono">{seg.duration.toFixed(2)}s</span>
                  </div>
                ))}
              </div>

              <div className="timeline-track-zoom">
                {(project?.zooms ?? []).map((zoom) => (
                  <div
                    key={zoom.id}
                    className="timeline-zoom-clip"
                    data-selected={selection?.kind === 'zoom' && selection.id === zoom.id}
                    style={{
                      left: zoom.startTime * pxPerSec,
                      width: Math.max(4, (zoom.endTime - zoom.startTime) * pxPerSec),
                    }}
                    onClick={(e) => {
                      e.stopPropagation();
                      setSelection({ kind: 'zoom', id: zoom.id });
                    }}
                  >
                    {zoom.scale.toFixed(2)}x · {zoom.mode === 'auto' ? '自动' : '固定'}
                  </div>
                ))}
              </div>

              <div ref={playheadRef} className="timeline-playhead" />
            </div>
          </div>
        </div>
      </section>

      {isExportOpen && project && projectFilePath && assetUrls ? (
        <ExportModal
          projectFilePath={projectFilePath}
          project={project}
          videoUrl={assetUrls.videoUrl}
          pointerTrack={pointerTrack}
          onClose={() => setIsExportOpen(false)}
          onComplete={(outputPath, returnToRecorder) => {
            setIsExportOpen(false);
            if (returnToRecorder) {
              showToast(`导出完成，即将返回录制: ${outputPath}`, 1500);
              if (returnTimerRef.current !== null) {
                window.clearTimeout(returnTimerRef.current);
              }
              returnTimerRef.current = window.setTimeout(() => {
                returnTimerRef.current = null;
                void handleBackToRecorder();
              }, 1000);
            } else {
              showToast(`导出完成: ${outputPath}`, 4000);
            }
          }}
        />
      ) : null}
    </main>
  );
}

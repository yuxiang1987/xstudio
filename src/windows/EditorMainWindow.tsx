import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { convertFileSrc } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { open } from '@tauri-apps/plugin-dialog';
import { CanvasParameterPill } from '../components/EditorControls';
import { ExportModal } from '../components/ExportModal';
import { DEFAULT_INSPECTOR_WIDTH, InspectorPanel } from '../components/InspectorPanel';
import { LeftSidebar } from '../components/LeftSidebar';
import { ShortcutsModal } from '../components/ShortcutsModal';
import { TimelinePanel, type TimelineViewMode } from '../components/TimelinePanel';
import { planAutoZooms } from '../core/autoZoomPlanner';
import { persistAndBroadcastTheme } from '../core/themeSync';
import {
  ASPECT_RATIO_TRANSITION_MS,
  type CanvasDimensions,
  getPreviewCanvasDimensions,
  interpolateCanvasDimensions,
} from '../core/canvasLayout';
import {
  ASPECT_RATIO_LABELS,
  ASPECT_RATIO_OPTIONS,
  type CanvasPillState,
  computeAutoTimelineHeight,
  computeEditorHorizontalLayout,
  EDITOR_COMPACT_MONITOR_STAGE_WIDTH,
  EDITOR_SIDEBAR_AUTO_COLLAPSE_WIDTH,
  findAdjacentMarker,
  formatTimecode,
  isEditableTarget,
  resolveEditorShortcut,
} from '../core/editorWorkbench';
import {
  applyUserPresetToProject,
  createUserPresetFromProject,
  deleteUserPreset,
  getDefaultUserPreset,
  loadUserPresets,
  setDefaultUserPreset,
  type UserPreset,
} from '../core/userPresets';
import { PointerTrackEngine } from '../core/pointerTrack';
import { computeZoomAnchorScrollLeft, TimelineMap } from '../core/timelineOps';
import type { AppEventMap, AspectRatioPreset, Marker, ProjectSchema } from '../core/types';
import { evaluateZoomState } from '../core/zoomInterpolator';
import { renderCompositeFrame } from '../renderer/compositeRenderer';
import { PlaybackController } from '../renderer/playbackController';
import { PreviewAudioMixer } from '../renderer/previewAudioMixer';
import {
  addMarkerAction,
  addZoomAction,
  applyProjectStep,
  beginProjectTransaction,
  clearLoadedProject,
  commitProjectTransaction,
  deleteSelectedAction,
  getEditorState,
  redoAction,
  removeMarkerAction,
  removeZoomByIdAction,
  renameMarkerAction,
  setInspectorRoute,
  setIsExportOpen,
  setIsPlaying,
  setLoadedProject,
  setPreviewQuality,
  setPxPerSec,
  setSelection,
  setTheme,
  setTool,
  showToast,
  splitClipAction,
  toggleSnap,
  toggleTheme,
  undoAction,
  updateProjectLive,
  useEditorStore,
} from '../store/editorStore';
import { ipcClient } from '../store/ipcClient';

const ASSET_PREFIX = 'asset://localhost/';
const TOPBAR_HEIGHT = 44;

function resolveWebviewAssetUrl(url: string): string {
  if (!url.startsWith(ASSET_PREFIX)) {
    return url;
  }
  return convertFileSrc(decodeURIComponent(url.slice(ASSET_PREFIX.length)));
}

function getErrorMessage(err: unknown): string {
  if (err && typeof err === 'object' && 'message' in err) {
    return String((err as { message: unknown }).message);
  }
  return String(err);
}

function scaleCanvasDims(dims: CanvasDimensions, scale: number): CanvasDimensions {
  if (scale === 1) return dims;
  return {
    width: Math.max(2, Math.round((dims.width * scale) / 2) * 2),
    height: Math.max(2, Math.round((dims.height * scale) / 2) * 2),
  };
}

export function EditorMainWindow() {
  const projectFilePath = useEditorStore((s) => s.projectFilePath);
  const project = useEditorStore((s) => s.project);
  const assetUrls = useEditorStore((s) => s.assetUrls);
  const pointerTrack = useEditorStore((s) => s.pointerTrack);
  const tool = useEditorStore((s) => s.tool);
  const selection = useEditorStore((s) => s.selection);
  const inspectorRoute = useEditorStore((s) => s.inspectorRoute);
  const pxPerSec = useEditorStore((s) => s.pxPerSec);
  const snapEnabled = useEditorStore((s) => s.snapEnabled);
  const isPlaying = useEditorStore((s) => s.isPlaying);
  const isExportOpen = useEditorStore((s) => s.isExportOpen);
  const theme = useEditorStore((s) => s.theme);
  const previewQuality = useEditorStore((s) => s.previewQuality);
  const canUndo = useEditorStore((s) => s.canUndo);
  const canRedo = useEditorStore((s) => s.canRedo);
  const toast = useEditorStore((s) => s.toast);

  const [viewport, setViewport] = useState(() => ({
    width: typeof window !== 'undefined' ? window.innerWidth : 1440,
    height: typeof window !== 'undefined' ? window.innerHeight : 900,
  }));
  const [sidebarOpen, setSidebarOpen] = useState(() =>
    typeof window !== 'undefined' ? window.innerWidth > EDITOR_SIDEBAR_AUTO_COLLAPSE_WIDTH : true,
  );
  const [inspectorWidth, setInspectorWidth] = useState(DEFAULT_INSPECTOR_WIDTH);
  const [customTimelineHeight, setCustomTimelineHeight] = useState<number | null>(null);
  const [timelineViewMode, setTimelineViewMode] = useState<TimelineViewMode>('video');
  const [waveformPeaks, setWaveformPeaks] = useState<readonly number[] | null>(null);
  const [isPresetOpen, setIsPresetOpen] = useState(false);
  const [userPresets, setUserPresets] = useState<UserPreset[]>(() => loadUserPresets());
  const [newPresetName, setNewPresetName] = useState('');
  const [isShortcutsOpen, setIsShortcutsOpen] = useState(false);
  const [canvasPill, setCanvasPill] = useState<CanvasPillState | null>(null);
  const [stageSize, setStageSize] = useState(() => ({
    width: computeEditorHorizontalLayout(
      typeof window !== 'undefined' ? window.innerWidth : 1440,
    ).stageNetWidth,
    height: 500,
  }));
  const [mediaSessionId, setMediaSessionId] = useState(0);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const canvasWrapRef = useRef<HTMLDivElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const sysAudioRef = useRef<HTMLAudioElement | null>(null);
  const micAudioRef = useRef<HTMLAudioElement | null>(null);
  const audioMixerRef = useRef<PreviewAudioMixer | null>(null);
  const playbackRef = useRef<PlaybackController | null>(null);
  const playheadRef = useRef<HTMLDivElement | null>(null);
  const progressFillRef = useRef<HTMLDivElement | null>(null);
  const timecodeRef = useRef<HTMLSpanElement | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const tracksRef = useRef<HTMLDivElement | null>(null);
  const stageRef = useRef<HTMLElement | null>(null);
  const presetMenuRef = useRef<HTMLDivElement | null>(null);

  const currentTimeRef = useRef<number>(0);
  const lastTimecodeAtRef = useRef<number>(0);
  const timelineMapRef = useRef<TimelineMap>(new TimelineMap([]));
  const pointerEngineRef = useRef<PointerTrackEngine | null>(null);
  const pxPerSecRef = useRef<number>(pxPerSec);
  const pendingScrollLeftRef = useRef<number | null>(null);
  const returnTimerRef = useRef<number | null>(null);
  const aspectRafRef = useRef<number | null>(null);
  const canvasSizeRef = useRef<CanvasDimensions>(getPreviewCanvasDimensions('16:9'));
  const canvasInitializedRef = useRef<boolean>(false);
  const waveformCacheRef = useRef<Map<string, number[]>>(new Map());
  const prevWidthRef = useRef<number>(viewport.width);
  const hasProject = project !== null;

  const timelineMap = useMemo(() => new TimelineMap(project?.clips ?? []), [project?.clips]);

  // Sync theme attribute across all windows and native Windows titlebar.
  useEffect(() => {
    persistAndBroadcastTheme(theme);
  }, [theme]);

  // Track window viewport and auto-collapse sidebar when crossing <= 1280px.
  useEffect(() => {
    const onResize = () => {
      const w = window.innerWidth;
      const h = window.innerHeight;
      setViewport({ width: w, height: h });
      if (prevWidthRef.current > EDITOR_SIDEBAR_AUTO_COLLAPSE_WIDTH && w <= EDITOR_SIDEBAR_AUTO_COLLAPSE_WIDTH) {
        setSidebarOpen(false);
      }
      prevWidthRef.current = w;
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  // Measure central stage for responsive playback bar & pill avoidance.
  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const ro = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      if (rect) {
        setStageSize({ width: rect.width, height: rect.height });
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Close preset popover on outside click.
  useEffect(() => {
    if (!isPresetOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      if (presetMenuRef.current && !presetMenuRef.current.contains(e.target as Node)) {
        setIsPresetOpen(false);
      }
    };
    window.addEventListener('pointerdown', onPointerDown);
    return () => window.removeEventListener('pointerdown', onPointerDown);
  }, [isPresetOpen]);

  useEffect(() => {
    timelineMapRef.current = timelineMap;
    playbackRef.current?.clampToDuration(timelineMap.totalDuration);
    if (currentTimeRef.current > timelineMap.totalDuration) {
      currentTimeRef.current = timelineMap.totalDuration;
    }
  }, [timelineMap]);

  useLayoutEffect(() => {
    pxPerSecRef.current = pxPerSec;
    if (playheadRef.current) {
      playheadRef.current.style.transform = `translate3d(${currentTimeRef.current * pxPerSec}px, 0, 0)`;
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

  // Fetch 100Hz waveform peaks on demand when switching to waveform view mode.
  useEffect(() => {
    if (timelineViewMode !== 'waveform' || !projectFilePath || !project) {
      return;
    }
    const cached = waveformCacheRef.current.get(projectFilePath);
    if (cached) {
      setWaveformPeaks(cached);
      return;
    }
    let cancelled = false;
    const bucketCount = Math.max(
      100,
      Math.min(12000, Math.ceil(Math.max(1, project.sourceMedia.durationSec) * 100)),
    );
    void ipcClient
      .loadWaveformPeaks({ projectFilePath, bucketCount })
      .then((res) => {
        if (cancelled) return;
        waveformCacheRef.current.set(projectFilePath, res.peaks);
        setWaveformPeaks(res.peaks);
      })
      .catch((err) => {
        if (!cancelled) {
          showToast(`波形加载失败: ${getErrorMessage(err)}`);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [timelineViewMode, projectFilePath, project?.sourceMedia.durationSec]);

  const persistProject = useCallback((next: ProjectSchema | null) => {
    const path = getEditorState().projectFilePath;
    if (!next || !path) return;
    void ipcClient.saveProject({ projectFilePath: path, project: next }).catch((err) => {
      showToast(`保存工程失败: ${getErrorMessage(err)}`);
    });
  }, []);

  const syncPlayheadDom = useCallback((time: number, forceTimecode = false) => {
    const total = timelineMapRef.current.totalDuration;
    if (playheadRef.current) {
      playheadRef.current.style.transform = `translate3d(${time * pxPerSecRef.current}px, 0, 0)`;
    }
    if (progressFillRef.current) {
      const ratio = total > 0 ? Math.min(1, Math.max(0, time / total)) : 0;
      progressFillRef.current.style.transform = `scaleX(${ratio})`;
    }
    const now = performance.now();
    if (timecodeRef.current && (forceTimecode || now - lastTimecodeAtRef.current >= 66)) {
      lastTimecodeAtRef.current = now;
      timecodeRef.current.textContent = `${formatTimecode(time)} / ${formatTimecode(total)}`;
    }
  }, []);

  const renderAtTime = useCallback((outputTime: number) => {
    const canvas = canvasRef.current;
    const currentProject = getEditorState().project;
    if (!canvas || !currentProject) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const video = videoRef.current;
    const frameSource = video && video.readyState >= 2 ? video : null;

    const pointerEval = pointerEngineRef.current
      ? pointerEngineRef.current.evaluateAtOutput(
          outputTime,
          timelineMapRef.current,
          currentProject.cursor,
        )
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
              clickEffect: currentProject.cursor.clickEffect,
              scale: currentProject.cursor.scale,
              cursorKind: pointerEval.cursorKind,
            }
          : null,
    });
  }, []);

  const seekToOutputTime = useCallback((outputTime: number) => {
    const controller = playbackRef.current;
    if (controller) {
      controller.seekToOutputTime(outputTime);
      return;
    }
    const total = timelineMapRef.current.totalDuration;
    const clamped = Math.min(Math.max(0, outputTime), total);
    currentTimeRef.current = clamped;
    syncPlayheadDom(clamped, true);
    renderAtTime(clamped);
  }, [renderAtTime, syncPlayheadDom]);

  const handleUserSeek = useCallback(
    (outputTime: number) => {
      if (getEditorState().isPlaying) {
        playbackRef.current?.pause();
        setIsPlaying(false);
      }
      seekToOutputTime(outputTime);
    },
    [seekToOutputTime],
  );

  const aspectRatio = project?.appearance.aspectRatio ?? '16:9';
  const sourceWidth = project?.sourceMedia.width ?? 0;
  const sourceHeight = project?.sourceMedia.height ?? 0;
  const hasCanvas = project !== null && assetUrls !== null;
  const qualityScale = previewQuality === 'smooth' ? 0.5 : 1;

  // Smoothly interpolate preview logical (W, H) over 220ms when aspect ratio changes.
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
    if (!canvas) return;

    const target = scaleCanvasDims(
      getPreviewCanvasDimensions(aspectRatio, { width: sourceWidth, height: sourceHeight }),
      qualityScale,
    );
    const applySize = (dims: CanvasDimensions) => {
      canvasSizeRef.current = dims;
      if (canvas.width !== dims.width) canvas.width = dims.width;
      if (canvas.height !== dims.height) canvas.height = dims.height;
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
      if (
        next.width !== canvasSizeRef.current.width ||
        next.height !== canvasSizeRef.current.height
      ) {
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
  }, [aspectRatio, sourceWidth, sourceHeight, qualityScale, hasCanvas, renderAtTime]);

  useEffect(() => {
    if (!project) return;
    syncPlayheadDom(currentTimeRef.current, true);
    renderAtTime(currentTimeRef.current);
  }, [project, renderAtTime, syncPlayheadDom]);

  // Initialize isolated PlaybackController and dual-stream PreviewAudioMixer.
  useEffect(() => {
    const mixer = new PreviewAudioMixer();
    const controller = new PlaybackController({
      getVideo: () => videoRef.current,
      getTotalDuration: () => timelineMapRef.current.totalDuration,
      mapOutputToSource: (outputTime) => timelineMapRef.current.outputToSource(outputTime),
      onSyncPlayhead: (outputTime, forceTimecode) => {
        currentTimeRef.current = outputTime;
        syncPlayheadDom(outputTime, forceTimecode);
      },
      onRender: (outputTime) => {
        renderAtTime(outputTime);
      },
      onAudioStart: (sourceTime) => {
        mixer.start(sourceTime);
      },
      onAudioPause: () => {
        mixer.pause();
      },
      onAudioSeek: (sourceTime) => {
        mixer.seek(sourceTime);
      },
      onAudioTick: (sourceTime, dtSec, isClipCut) => {
        mixer.tick(sourceTime, dtSec, isClipCut);
      },
      onPlaybackEnded: () => {
        setIsPlaying(false);
      },
    });
    audioMixerRef.current = mixer;
    playbackRef.current = controller;

    return () => {
      controller.dispose();
      mixer.dispose();
      playbackRef.current = null;
      audioMixerRef.current = null;
    };
  }, [renderAtTime, syncPlayheadDom]);

  // Bind hidden <audio> elements whenever the loaded project or audio URLs change.
  useEffect(() => {
    audioMixerRef.current?.setTracks(
      sysAudioRef.current,
      Boolean(assetUrls?.systemAudioUrl),
      micAudioRef.current,
      Boolean(assetUrls?.micAudioUrl),
    );
    const currentProject = getEditorState().project;
    if (currentProject) {
      audioMixerRef.current?.setMixConfig(currentProject.audioMix);
    }
  }, [projectFilePath, mediaSessionId, assetUrls?.systemAudioUrl, assetUrls?.micAudioUrl]);

  // Push volume and ducking toggle updates into the WebAudio graph.
  useEffect(() => {
    if (project) {
      audioMixerRef.current?.setMixConfig(project.audioMix);
    }
  }, [project?.audioMix]);

  // Independent 60 FPS playback loop (zero React re-renders per frame).
  useEffect(() => {
    const controller = playbackRef.current;
    if (!controller || !isPlaying || !hasProject) return;
    controller.start();
    return () => {
      controller.pause();
    };
  }, [isPlaying, hasProject]);

  const openProjectByPath = useCallback(async (filePath: string, autoPlanZoom: boolean) => {
    try {
      const [loaded, track] = await Promise.all([
        ipcClient.loadProject({ projectFilePath: filePath }),
        ipcClient.loadPointerTrack({ projectFilePath: filePath }).catch(() => null),
      ]);

      let nextProject = loaded.project;
      if (autoPlanZoom) {
        const defaultPreset = getDefaultUserPreset(loadUserPresets());
        if (defaultPreset) {
          nextProject = applyUserPresetToProject(nextProject, defaultPreset);
          if (defaultPreset.theme) {
            setTheme(defaultPreset.theme);
          }
        }
        if (track) {
          const zooms = planAutoZooms(track, nextProject.clips);
          nextProject = { ...nextProject, zooms };
        }
        await ipcClient
          .saveProject({ projectFilePath: filePath, project: nextProject })
          .catch(() => {});
        const zoomCount = nextProject.zooms.length;
        const presetHint = defaultPreset ? `并已套用默认预设「${defaultPreset.name}」` : '';
        showToast(
          zoomCount > 0
            ? `已自动生成 ${zoomCount} 个运镜缩放块${presetHint}`
            : defaultPreset
              ? `已套用默认预设「${defaultPreset.name}」`
              : '未检测到有效点击，未生成缩放块',
        );
      }

      playbackRef.current?.reset();
      audioMixerRef.current?.dispose();
      currentTimeRef.current = 0;
      setMediaSessionId((v) => v + 1);
      waveformCacheRef.current.delete(filePath);
      setWaveformPeaks(null);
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
  }, []);

  const handleAddMarker = useCallback(() => {
    const next = addMarkerAction(currentTimeRef.current);
    if (next) {
      persistProject(next);
      showToast('已在当前播放头添加标记', 1500);
    }
  }, [persistProject]);

  // Listen to backend open-project and global add-marker events.
  useEffect(() => {
    let active = true;
    const unlisteners: (() => void)[] = [];

    const register = async () => {
      try {
        const u1 = await listen<AppEventMap['editor://open-project']>(
          'editor://open-project',
          (event) => {
            if (!active) return;
            void openProjectByPath(event.payload.projectFilePath, event.payload.autoPlanZoom);
          },
        );
        if (active) unlisteners.push(u1);
        else u1();

        const u2 = await listen<AppEventMap['editor://shortcut-add-marker']>(
          'editor://shortcut-add-marker',
          () => {
            if (!active) return;
            const st = getEditorState();
            if (st.project && !st.isExportOpen) {
              const next = addMarkerAction(currentTimeRef.current);
              if (next) {
                persistProject(next);
                showToast('已通过全局热键添加标记', 1500);
              }
            }
          },
        );
        if (active) unlisteners.push(u2);
        else u2();
      } catch (err) {
        if (active) {
          showToast(`事件监听注册失败: ${getErrorMessage(err)}`);
        }
      }
    };

    void register();
    return () => {
      active = false;
      for (const fn of unlisteners) fn();
    };
  }, [openProjectByPath, persistProject]);

  const handleOpenDialog = async () => {
    try {
      const selected = await open({
        multiple: false,
        filters: [{ name: 'KinoCap 工程', extensions: ['xsc'] }],
      });
      if (typeof selected === 'string') {
        await openProjectByPath(selected, false);
      }
    } catch (err) {
      showToast(`打开文件对话框失败: ${getErrorMessage(err)}`, 4000);
    }
  };

  const handleNewRecording = useCallback(async () => {
    if (returnTimerRef.current !== null) {
      window.clearTimeout(returnTimerRef.current);
      returnTimerRef.current = null;
    }
    setIsPlaying(false);
    setIsPresetOpen(false);
    setIsShortcutsOpen(false);

    const st = getEditorState();
    if (st.project && st.projectFilePath) {
      try {
        await ipcClient.saveProject({ projectFilePath: st.projectFilePath, project: st.project });
      } catch (err) {
        showToast(`保存工程失败，已取消切换: ${getErrorMessage(err)}`, 4000);
        return;
      }
    }

    playbackRef.current?.reset();
    audioMixerRef.current?.dispose();
    currentTimeRef.current = 0;

    const video = videoRef.current;
    if (video) {
      video.pause();
      video.removeAttribute('src');
      video.load();
    }
    for (const audioEl of [sysAudioRef.current, micAudioRef.current]) {
      if (audioEl) {
        audioEl.pause();
        audioEl.removeAttribute('src');
        audioEl.load();
      }
    }
    waveformCacheRef.current.clear();
    setWaveformPeaks(null);
    clearLoadedProject();

    await ipcClient.switchAppWindow({ target: 'recorder' }).catch((err) => {
      showToast(getErrorMessage(err));
    });
  }, []);

  const handleTogglePlay = useCallback(() => {
    const st = getEditorState();
    if (!st.project) return;
    if (!st.isPlaying) {
      audioMixerRef.current?.unlock();
      if (currentTimeRef.current >= timelineMapRef.current.totalDuration) {
        seekToOutputTime(0);
      }
    }
    setIsPlaying(!st.isPlaying);
  }, [seekToOutputTime]);

  const handleSplitAtPlayhead = useCallback(() => {
    const time = currentTimeRef.current;
    const seg = timelineMapRef.current.findSegmentAtOutput(time);
    if (!seg) return;
    persistProject(splitClipAction(seg.clipId, time));
  }, [persistProject]);

  const handleSplitClipAt = useCallback(
    (clipId: string, time: number) => {
      persistProject(splitClipAction(clipId, time));
    },
    [persistProject],
  );

  const handleDeleteSelected = useCallback(() => {
    persistProject(deleteSelectedAction());
  }, [persistProject]);

  const handleAddZoom = useCallback(() => {
    persistProject(addZoomAction(currentTimeRef.current));
  }, [persistProject]);

  const handleUndo = useCallback(() => {
    persistProject(undoAction());
  }, [persistProject]);

  const handleRedo = useCallback(() => {
    persistProject(redoAction());
  }, [persistProject]);

  const handleApplyStep = useCallback(
    (updater: (prev: ProjectSchema) => ProjectSchema) => {
      persistProject(applyProjectStep(updater));
    },
    [persistProject],
  );

  const handleCommitTransaction = useCallback(() => {
    const committed = commitProjectTransaction();
    if (committed) {
      persistProject(getEditorState().project);
    }
  }, [persistProject]);

  const handleAutoPlanZooms = useCallback(() => {
    const st = getEditorState();
    if (!st.project) return;
    if (!st.pointerTrack) {
      showToast('当前工程缺少光标轨迹，无法自动规划缩放');
      return;
    }
    const zooms = planAutoZooms(st.pointerTrack, st.project.clips);
    handleApplyStep((prev) => ({ ...prev, zooms }));
    showToast(
      zooms.length > 0 ? `已重新规划 ${zooms.length} 个运镜缩放块` : '未检测到有效点击，已清空缩放块',
    );
  }, [handleApplyStep]);

  const handleJumpMarker = useCallback(
    (direction: 'prev' | 'next') => {
      const currentProject = getEditorState().project;
      if (!currentProject) return;
      const target = findAdjacentMarker(currentProject.markers, currentTimeRef.current, direction);
      if (target) {
        setSelection({ kind: 'marker', id: target.id });
        handleUserSeek(target.time);
      } else {
        showToast(direction === 'prev' ? '已位于首个标记之前' : '之后没有更多标记', 1400);
      }
    },
    [handleUserSeek],
  );

  const handleSaveUserPreset = () => {
    const current = getEditorState().project;
    if (!current) return;
    const trimmed = newPresetName.trim();
    if (!trimmed) {
      showToast('请先输入预设名称', 1600);
      return;
    }
    const nextList = createUserPresetFromProject(userPresets, trimmed, current, theme);
    setUserPresets(nextList);
    setNewPresetName('');
    showToast(`已保存预设：${trimmed}`, 1800);
  };

  const handleApplyUserPreset = (preset: UserPreset) => {
    handleApplyStep((prev) => applyUserPresetToProject(prev, preset));
    if (preset.theme) {
      setTheme(preset.theme);
    }
    setIsPresetOpen(false);
    showToast(`已应用预设：${preset.name}`, 1800);
  };

  const handleToggleDefaultPreset = (presetId: string) => {
    const nextList = setDefaultUserPreset(userPresets, presetId);
    setUserPresets(nextList);
    const active = getDefaultUserPreset(nextList);
    showToast(active ? `已设「${active.name}」为默认预设` : '已取消默认预设', 1600);
  };

  const handleDeleteUserPreset = (preset: UserPreset) => {
    const nextList = deleteUserPreset(userPresets, preset.id);
    setUserPresets(nextList);
    showToast(`已删除预设：${preset.name}`, 1600);
  };

  // Global Windows keyboard shortcuts.
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const action = resolveEditorShortcut(
        {
          key: e.key,
          code: e.code,
          ctrlKey: e.ctrlKey,
          metaKey: e.metaKey,
          shiftKey: e.shiftKey,
          altKey: e.altKey,
        },
        {
          isEditable: isEditableTarget(e.target as HTMLElement | null),
          isExportOpen: getEditorState().isExportOpen,
          isShortcutsOpen,
          isPresetOpen,
        },
      );
      if (!action) return;

      e.preventDefault();
      switch (action) {
        case 'undo':
          handleUndo();
          break;
        case 'redo':
          handleRedo();
          break;
        case 'export':
          if (getEditorState().project && getEditorState().assetUrls) {
            setIsPlaying(false);
            setIsExportOpen(true);
          }
          break;
        case 'toggleShortcuts':
          setIsShortcutsOpen((v) => !v);
          break;
        case 'escape':
          if (isShortcutsOpen) setIsShortcutsOpen(false);
          else if (isPresetOpen) setIsPresetOpen(false);
          else if (window.innerWidth < 1120 && sidebarOpen) setSidebarOpen(false);
          else if (getEditorState().tool === 'razor') setTool('select');
          break;
        case 'togglePlay':
          handleTogglePlay();
          break;
        case 'toggleRazor':
          setTool(getEditorState().tool === 'razor' ? 'select' : 'razor');
          break;
        case 'addMarker':
          handleAddMarker();
          break;
        case 'deleteSelected':
          handleDeleteSelected();
          break;
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    handleAddMarker,
    handleDeleteSelected,
    handleRedo,
    handleTogglePlay,
    handleUndo,
    isPresetOpen,
    isShortcutsOpen,
    sidebarOpen,
  ]);

  const handleTimelineZoomChange = useCallback((newPxPerSec: number, explicitAnchorX?: number) => {
    const scrollEl = scrollRef.current;
    const oldPx = pxPerSecRef.current;
    if (scrollEl) {
      let anchorOffsetX = explicitAnchorX;
      if (anchorOffsetX === undefined) {
        const playheadX = currentTimeRef.current * oldPx - scrollEl.scrollLeft;
        anchorOffsetX =
          playheadX >= 0 && playheadX <= scrollEl.clientWidth
            ? playheadX
            : scrollEl.clientWidth / 2;
      }
      pendingScrollLeftRef.current = computeZoomAnchorScrollLeft(
        scrollEl.scrollLeft,
        anchorOffsetX,
        oldPx,
        newPxPerSec,
      );
    }
    setPxPerSec(newPxPerSec);
  }, []);

  const handleProgressPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!project) return;
    const el = e.currentTarget;
    const seekFromEvent = (clientX: number) => {
      const rect = el.getBoundingClientRect();
      const ratio = Math.min(1, Math.max(0, (clientX - rect.left) / Math.max(1, rect.width)));
      handleUserSeek(ratio * timelineMapRef.current.totalDuration);
    };
    seekFromEvent(e.clientX);
    const onMove = (ev: PointerEvent) => seekFromEvent(ev.clientX);
    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp, { once: true });
    window.addEventListener('pointercancel', onUp, { once: true });
  };

  const activeFixedZoom =
    project && inspectorRoute.kind === 'zoomClip'
      ? project.zooms.find((z) => z.id === inspectorRoute.clipId && z.mode === 'fixed') ?? null
      : null;

  const handleCanvasPointerDown = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!activeFixedZoom) return;
    const canvas = canvasRef.current;
    if (!canvas) return;
    e.preventDefault();
    const zoomId = activeFixedZoom.id;
    beginProjectTransaction();

    const updateFocus = (clientX: number, clientY: number) => {
      const rect = canvas.getBoundingClientRect();
      const x = Math.min(1, Math.max(0, (clientX - rect.left) / Math.max(1, rect.width)));
      const y = Math.min(1, Math.max(0, (clientY - rect.top) / Math.max(1, rect.height)));
      const rx = Math.round(x * 1000) / 1000;
      const ry = Math.round(y * 1000) / 1000;
      updateProjectLive((prev) => ({
        ...prev,
        zooms: prev.zooms.map((z) => (z.id === zoomId ? { ...z, focus: { x: rx, y: ry } } : z)),
      }));
      setCanvasPill({
        label: '固定焦点',
        value: `X ${Math.round(rx * 100)}% · Y ${Math.round(ry * 100)}%`,
        objectY: ry,
      });
    };

    updateFocus(e.clientX, e.clientY);
    const onMove = (ev: PointerEvent) => updateFocus(ev.clientX, ev.clientY);
    const finish = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish);
      handleCommitTransaction();
      setCanvasPill(null);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', finish, { once: true });
    window.addEventListener('pointercancel', finish, { once: true });
  };

  const availableHeight = Math.max(380, viewport.height - TOPBAR_HEIGHT);
  const maxTimelineHeight = Math.max(150, availableHeight - 220);
  const autoTimelineHeight = computeAutoTimelineHeight(availableHeight);
  const panelHeight = Math.min(
    maxTimelineHeight,
    Math.max(150, customTimelineHeight ?? autoTimelineHeight),
  );

  const horizontalLayout = computeEditorHorizontalLayout(viewport.width, {
    sidebarOpen,
    inspectorWidth,
  });
  const isNarrow = horizontalLayout.isNarrowWindow;
  const compactMonitor = stageSize.width < EDITOR_COMPACT_MONITOR_STAGE_WIDTH;
  const audioSessionKey = assetUrls
    ? `${mediaSessionId}-${projectFilePath ?? 'none'}-${assetUrls.systemAudioUrl ?? 'empty'}-${assetUrls.micAudioUrl ?? 'empty'}`
    : 'none';

  return (
    <main className="editor-root" data-window="editor-main" data-narrow={isNarrow}>
      <header className="editor-topbar">
        <div className="editor-topbar-group editor-topbar-left">
          <button
            type="button"
            className="editor-icon-btn"
            data-active={sidebarOpen}
            onClick={() => setSidebarOpen((v) => !v)}
            aria-label={sidebarOpen ? '收起左侧栏' : '展开左侧栏'}
            title={sidebarOpen ? '收起左侧栏' : '展开左侧栏'}
          >
            <svg viewBox="0 0 16 16" className="tb-icon" aria-hidden="true">
              <rect x="2" y="2.5" width="12" height="11" rx="2" fill="none" stroke="currentColor" strokeWidth="1.4" />
              <line x1="6" y1="2.5" x2="6" y2="13.5" stroke="currentColor" strokeWidth="1.3" />
            </svg>
          </button>

          <img
            className="editor-brand-lockup"
            src={theme === 'dark' ? '/brand-lockup-dark.svg' : '/brand-lockup-light.svg'}
            alt="KinoCap"
            draggable={false}
          />

          <button
            type="button"
            className="editor-title-btn"
            onClick={() => void handleOpenDialog()}
            title={project ? `${project.title}（点击打开其他工程）` : '点击打开 .xsc 工程'}
          >
            {project ? project.title : 'KinoCap 编辑器'}
          </button>

          <button
            type="button"
            className="tb-btn"
            onClick={() => void handleNewRecording()}
            title="保存当前工程并返回录制岛"
          >
            新建录制
          </button>

          <span className="topbar-divider" aria-hidden="true" />

          <button
            type="button"
            className="editor-icon-btn"
            disabled={!canUndo}
            onClick={handleUndo}
            aria-label="撤销"
            title="撤销 (Ctrl+Z)"
          >
            ↶
          </button>
          <button
            type="button"
            className="editor-icon-btn"
            disabled={!canRedo}
            onClick={handleRedo}
            aria-label="重做"
            title="重做 (Ctrl+Y / Ctrl+Shift+Z)"
          >
            ↷
          </button>
        </div>

        <div className="tb-spacer" />

        <div className="editor-topbar-group editor-topbar-right">
          <div ref={presetMenuRef} className="preset-dropdown">
            <button
              type="button"
              className="tb-btn"
              disabled={!project}
              data-active={isPresetOpen}
              onClick={() => setIsPresetOpen((v) => !v)}
              aria-haspopup="menu"
              aria-expanded={isPresetOpen}
            >
              我的预设 ▾
            </button>
            {isPresetOpen && project ? (
              <div className="preset-menu" role="menu">
                <div className="preset-create-row">
                  <input
                    type="text"
                    className="preset-name-input"
                    placeholder="输入名称保存当前设置..."
                    maxLength={24}
                    value={newPresetName}
                    onChange={(e) => setNewPresetName(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        e.preventDefault();
                        handleSaveUserPreset();
                      }
                    }}
                  />
                  <button
                    type="button"
                    className="preset-save-btn"
                    disabled={newPresetName.trim().length === 0}
                    onClick={handleSaveUserPreset}
                  >
                    保存
                  </button>
                </div>

                {userPresets.length === 0 ? (
                  <div className="preset-empty-tip">
                    暂无已保存预设，调好右侧参数后输入名称即可保存
                  </div>
                ) : (
                  <div className="preset-list">
                    {userPresets.map((preset) => (
                      <div key={preset.id} className="preset-item-row">
                        <button
                          type="button"
                          role="menuitem"
                          className="preset-apply-btn"
                          onClick={() => handleApplyUserPreset(preset)}
                        >
                          <span className="preset-menu-name">{preset.name}</span>
                          <span className="preset-menu-desc">
                            {ASPECT_RATIO_LABELS[preset.appearance.aspectRatio]} ·{' '}
                            {preset.appearance.showBackground === false
                              ? '无背景'
                              : `边距 ${preset.appearance.padding}px`}
                            {(preset.appearance.borderWidth ?? 0) > 0
                              ? ` · ${preset.appearance.borderWidth}px 边`
                              : ''}
                          </span>
                        </button>
                        <button
                          type="button"
                          className="preset-action-btn"
                          data-active={preset.isDefault}
                          title={preset.isDefault ? '点击取消默认' : '设为新录制默认预设'}
                          onClick={() => handleToggleDefaultPreset(preset.id)}
                        >
                          {preset.isDefault ? '默认' : '设默认'}
                        </button>
                        <button
                          type="button"
                          className="preset-action-btn danger"
                          title="删除预设"
                          aria-label={`删除预设 ${preset.name}`}
                          onClick={() => handleDeleteUserPreset(preset)}
                        >
                          ×
                        </button>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            ) : null}
          </div>

          <button
            type="button"
            className="editor-icon-btn"
            onClick={toggleTheme}
            aria-label={theme === 'light' ? '切换深色主题' : '切换浅色主题'}
            title={theme === 'light' ? '切换深色主题' : '切换浅色主题'}
          >
            {theme === 'light' ? '☾' : '☀'}
          </button>

          <button
            type="button"
            className="editor-icon-btn"
            onClick={() => setIsShortcutsOpen((v) => !v)}
            aria-label="快捷键速查"
            title="快捷键速查 (Ctrl+/)"
          >
            ?
          </button>

          <button
            type="button"
            className="editor-export-btn"
            disabled={!project || !assetUrls}
            onClick={() => {
              setIsPlaying(false);
              setIsExportOpen(true);
            }}
            title="导出成片 (Ctrl+E)"
          >
            导出
          </button>
        </div>
      </header>

      <div className="editor-workspace">
        <LeftSidebar
          open={sidebarOpen}
          overlay={horizontalLayout.sidebarOverlay}
          segments={timelineMap.segments}
          markers={project?.markers ?? []}
          selection={selection}
          onSelectClip={(clipId, outputStart) => {
            setSelection({ kind: 'clip', id: clipId });
            handleUserSeek(outputStart);
          }}
          onSelectMarker={(marker: Marker) => {
            setSelection({ kind: 'marker', id: marker.id });
            handleUserSeek(marker.time);
          }}
          onRenameMarker={(markerId, label) => {
            persistProject(renameMarkerAction(markerId, label));
          }}
          onDeleteMarker={(markerId) => {
            persistProject(removeMarkerAction(markerId));
          }}
          onCloseOverlay={() => setSidebarOpen(false)}
        />

        <section
          ref={stageRef}
          className="editor-stage"
          data-compact={horizontalLayout.compactTimelineControls}
        >
          {project && assetUrls ? (
            <>
              <div ref={canvasWrapRef} className="editor-canvas-wrap">
                <div className="editor-canvas-frame">
                  <canvas
                    ref={canvasRef}
                    className="editor-canvas"
                    data-focus-drag={activeFixedZoom !== null}
                    onPointerDown={handleCanvasPointerDown}
                  />
                  {activeFixedZoom ? (
                    <div
                      className="canvas-focus-marker"
                      style={{
                        left: `${activeFixedZoom.focus.x * 100}%`,
                        top: `${activeFixedZoom.focus.y * 100}%`,
                      }}
                      aria-hidden="true"
                    />
                  ) : null}
                  <CanvasParameterPill pill={canvasPill} stageHeight={stageSize.height} />
                </div>
                <video
                  ref={videoRef}
                  src={assetUrls.videoUrl}
                  crossOrigin="anonymous"
                  muted
                  playsInline
                  preload="auto"
                  style={{ display: 'none' }}
                  onLoadedData={() => renderAtTime(currentTimeRef.current)}
                  onSeeked={() => playbackRef.current?.handleSeeked()}
                  onError={(e) => {
                    const err = e.currentTarget.error;
                    showToast(`预览视频加载失败 (code=${err?.code ?? 'unknown'})`, 4000);
                  }}
                />
                <audio
                  key={`sys-${audioSessionKey}`}
                  ref={sysAudioRef}
                  src={assetUrls.systemAudioUrl ?? undefined}
                  crossOrigin="anonymous"
                  preload="auto"
                  playsInline
                  style={{ display: 'none' }}
                />
                <audio
                  key={`mic-${audioSessionKey}`}
                  ref={micAudioRef}
                  src={assetUrls.micAudioUrl ?? undefined}
                  crossOrigin="anonymous"
                  preload="auto"
                  playsInline
                  style={{ display: 'none' }}
                />
              </div>

              <div className="monitor-bar" data-compact={compactMonitor}>
                <div
                  className="monitor-scrub"
                  onPointerDown={handleProgressPointerDown}
                  title="点击或拖拽快速定位播放头"
                >
                  <div className="monitor-scrub-track">
                    <div ref={progressFillRef} className="monitor-scrub-fill" />
                  </div>
                </div>

                <div className="monitor-controls">
                  <div className="monitor-zone monitor-zone-left">
                    <select
                      className="monitor-ratio-select font-mono"
                      value={project.appearance.aspectRatio}
                      aria-label="画布比例"
                      onChange={(e) => {
                        const nextRatio = e.target.value as AspectRatioPreset;
                        handleApplyStep((prev) => ({
                          ...prev,
                          appearance: { ...prev.appearance, aspectRatio: nextRatio },
                        }));
                      }}
                    >
                      {ASPECT_RATIO_OPTIONS.map((ratio) => (
                        <option key={ratio} value={ratio}>
                          {ASPECT_RATIO_LABELS[ratio]}
                        </option>
                      ))}
                    </select>

                    <button
                      type="button"
                      className="monitor-btn"
                      data-active={project.appearance.tilt3D}
                      onClick={() =>
                        handleApplyStep((prev) => ({
                          ...prev,
                          appearance: { ...prev.appearance, tilt3D: !prev.appearance.tilt3D },
                        }))
                      }
                      aria-label="屏幕 3D 透视"
                      title="屏幕 3D 透视"
                    >
                      <span aria-hidden="true">◇</span>
                      {!compactMonitor ? <span>3D 透视</span> : null}
                    </button>

                    <button
                      type="button"
                      className="monitor-btn"
                      onClick={handleAddZoom}
                      aria-label="在播放头添加缩放块"
                      title="在播放头添加缩放块"
                    >
                      <span aria-hidden="true">+</span>
                      {!compactMonitor ? <span>缩放</span> : null}
                    </button>
                  </div>

                  <div className="monitor-zone monitor-zone-center">
                    <button
                      type="button"
                      className="editor-icon-btn"
                      onClick={() => handleJumpMarker('prev')}
                      aria-label="上一标记"
                      title="上一标记"
                    >
                      ⏮
                    </button>
                    <button
                      type="button"
                      className="monitor-play-btn"
                      onClick={handleTogglePlay}
                      aria-label={isPlaying ? '暂停' : '播放'}
                      title={isPlaying ? '暂停 (Space)' : '播放 (Space)'}
                    >
                      {isPlaying ? '❚❚' : '▶'}
                    </button>
                    <button
                      type="button"
                      className="editor-icon-btn"
                      onClick={() => handleJumpMarker('next')}
                      aria-label="下一标记"
                      title="下一标记"
                    >
                      ⏭
                    </button>
                  </div>

                  <div className="monitor-zone monitor-zone-right">
                    <span ref={timecodeRef} className="editor-timecode font-mono">
                      00:00.00 / {formatTimecode(timelineMap.totalDuration)}
                    </span>
                    <div className="segmented-control monitor-quality">
                      <button
                        type="button"
                        className="segmented-item"
                        data-active={previewQuality === 'smooth'}
                        onClick={() => setPreviewQuality('smooth')}
                      >
                        流畅
                      </button>
                      <button
                        type="button"
                        className="segmented-item"
                        data-active={previewQuality === 'original'}
                        onClick={() => setPreviewQuality('original')}
                      >
                        原画
                      </button>
                    </div>
                  </div>
                </div>
              </div>
            </>
          ) : (
            <div className="editor-empty">
              <p style={{ margin: 0 }}>尚未加载工程，请先录制或打开本地 `.xsc` 工程文件。</p>
              <div className="editor-topbar-group">
                <button
                  type="button"
                  className="editor-export-btn"
                  onClick={() => void handleOpenDialog()}
                >
                  打开工程
                </button>
                <button
                  type="button"
                  className="recorder-btn"
                  onClick={() => void handleNewRecording()}
                >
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

        <InspectorPanel
          project={project}
          route={inspectorRoute}
          width={horizontalLayout.effectiveInspectorWidth}
          resizable={horizontalLayout.inspectorResizable}
          onWidthChange={setInspectorWidth}
          onRouteChange={setInspectorRoute}
          onBeginTransaction={beginProjectTransaction}
          onUpdateLive={updateProjectLive}
          onCommitTransaction={handleCommitTransaction}
          onApplyStep={handleApplyStep}
          onAutoPlanZooms={handleAutoPlanZooms}
          onDeleteZoom={(zoomId) => persistProject(removeZoomByIdAction(zoomId))}
          onPillUpdate={setCanvasPill}
        />
      </div>

      <TimelinePanel
        project={project}
        segments={timelineMap.segments}
        totalDuration={timelineMap.totalDuration}
        tool={tool}
        selection={selection}
        pxPerSec={pxPerSec}
        snapEnabled={snapEnabled}
        viewMode={timelineViewMode}
        waveformPeaks={waveformPeaks}
        panelHeight={panelHeight}
        maxPanelHeight={maxTimelineHeight}
        windowWidth={viewport.width}
        modalOpen={isExportOpen || isShortcutsOpen || isPresetOpen}
        scrollRef={scrollRef}
        tracksRef={tracksRef}
        playheadRef={playheadRef}
        getCurrentTime={() => currentTimeRef.current}
        onPanelHeightChange={setCustomTimelineHeight}
        onPanelHeightReset={() => setCustomTimelineHeight(null)}
        onSetTool={(next) => {
          setTool(next);
          if (next === 'razor') {
            showToast('已切换切割工具：点击主视频轨片段切开，或点「分段」', 1800);
          }
        }}
        onSplitAtPlayhead={handleSplitAtPlayhead}
        onSplitClipAt={handleSplitClipAt}
        onDeleteSelected={handleDeleteSelected}
        onAddMarker={handleAddMarker}
        onSetViewMode={setTimelineViewMode}
        onToggleSnap={toggleSnap}
        onAutoPlanZooms={handleAutoPlanZooms}
        onZoomChange={handleTimelineZoomChange}
        onSelect={setSelection}
        onSeek={handleUserSeek}
        onBeginTransaction={beginProjectTransaction}
        onUpdateLive={updateProjectLive}
        onCommitTransaction={handleCommitTransaction}
        onPillUpdate={setCanvasPill}
      />

      <ShortcutsModal open={isShortcutsOpen} onClose={() => setIsShortcutsOpen(false)} />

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
                void handleNewRecording();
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

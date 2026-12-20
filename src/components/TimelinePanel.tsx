import { type RefObject, useEffect, useMemo, useRef, useState } from 'react';
import {
  type CanvasPillState,
  computeTimelineTrackHeights,
  EDITOR_COMPACT_BREAKPOINT,
  EDITOR_NARROW_BREAKPOINT,
  formatTimecode,
} from '../core/editorWorkbench';
import {
  resizeZoomClip,
  snapTimelineTime,
  type TimelineSegment,
} from '../core/timelineOps';
import type { Marker, ProjectSchema, ZoomClip } from '../core/types';
import {
  MAX_PX_PER_SEC,
  MIN_PX_PER_SEC,
  type SelectionTarget,
  type TimelineTool,
} from '../store/editorStore';

export type TimelineViewMode = 'video' | 'waveform';

export interface TimelinePanelProps {
  project: ProjectSchema | null;
  segments: readonly TimelineSegment[];
  totalDuration: number;
  tool: TimelineTool;
  selection: SelectionTarget;
  pxPerSec: number;
  snapEnabled: boolean;
  viewMode: TimelineViewMode;
  waveformPeaks: readonly number[] | null;
  panelHeight: number;
  maxPanelHeight: number;
  windowWidth: number;
  modalOpen: boolean;
  scrollRef: RefObject<HTMLDivElement | null>;
  tracksRef: RefObject<HTMLDivElement | null>;
  playheadRef: RefObject<HTMLDivElement | null>;
  getCurrentTime: () => number;
  onPanelHeightChange: (next: number) => void;
  onPanelHeightReset: () => void;
  onSetTool: (tool: TimelineTool) => void;
  onSplitAtPlayhead: () => void;
  onSplitClipAt: (clipId: string, time: number) => void;
  onDeleteSelected: () => void;
  onAddMarker: () => void;
  onSetViewMode: (mode: TimelineViewMode) => void;
  onToggleSnap: () => void;
  onAutoPlanZooms: () => void;
  onZoomChange: (nextPxPerSec: number, anchorOffsetX?: number) => void;
  onSelect: (selection: SelectionTarget) => void;
  onSeek: (time: number) => void;
  onBeginTransaction: () => void;
  onUpdateLive: (updater: (prev: ProjectSchema) => ProjectSchema) => void;
  onCommitTransaction: () => void;
  onPillUpdate: (pill: CanvasPillState | null) => void;
}

function ClipWaveform({
  peaks,
  sourceDuration,
  sourceStart,
  sourceEnd,
  clipWidthPx,
}: {
  peaks: readonly number[];
  sourceDuration: number;
  sourceStart: number;
  sourceEnd: number;
  clipWidthPx: number;
}) {
  const pathD = useMemo(() => {
    if (peaks.length === 0 || sourceDuration <= 0 || clipWidthPx < 6) {
      return '';
    }
    const startIdx = Math.max(0, Math.floor((sourceStart / sourceDuration) * peaks.length));
    const endIdx = Math.min(peaks.length, Math.ceil((sourceEnd / sourceDuration) * peaks.length));
    const span = Math.max(1, endIdx - startIdx);
    const barCount = Math.min(180, Math.max(8, Math.floor(clipWidthPx / 3)));
    const step = span / barCount;
    const parts: string[] = [];
    for (let i = 0; i < barCount; i += 1) {
      const a = startIdx + Math.floor(i * step);
      const b = Math.min(endIdx, Math.max(a + 1, startIdx + Math.floor((i + 1) * step)));
      let peak = 0;
      for (let j = a; j < b; j += 1) {
        if (peaks[j] > peak) peak = peaks[j];
      }
      const x = ((i + 0.5) / barCount) * 100;
      const h = Math.max(8, Math.min(100, peak * 100));
      parts.push(`M${x.toFixed(2)},100V${(100 - h).toFixed(2)}`);
    }
    return parts.join('');
  }, [peaks, sourceDuration, sourceStart, sourceEnd, clipWidthPx]);

  if (!pathD) return null;

  return (
    <svg
      className="timeline-clip-waveform"
      viewBox="0 0 100 100"
      preserveAspectRatio="none"
      aria-hidden="true"
    >
      <path d={pathD} stroke="var(--waveform-ink)" strokeWidth="1.6" vectorEffect="non-scaling-stroke" />
    </svg>
  );
}

export function TimelinePanel({
  project,
  segments,
  totalDuration,
  tool,
  selection,
  pxPerSec,
  snapEnabled,
  viewMode,
  waveformPeaks,
  panelHeight,
  maxPanelHeight,
  windowWidth,
  modalOpen,
  scrollRef,
  tracksRef,
  playheadRef,
  getCurrentTime,
  onPanelHeightChange,
  onPanelHeightReset,
  onSetTool,
  onSplitAtPlayhead,
  onSplitClipAt,
  onDeleteSelected,
  onAddMarker,
  onSetViewMode,
  onToggleSnap,
  onAutoPlanZooms,
  onZoomChange,
  onSelect,
  onSeek,
  onBeginTransaction,
  onUpdateLive,
  onCommitTransaction,
  onPillUpdate,
}: TimelinePanelProps) {
  const [scrollMetrics, setScrollMetrics] = useState({ left: 0, clientWidth: 800 });
  const [manualCollapsedHeaders, setManualCollapsedHeaders] = useState(false);
  const overviewTrackRef = useRef<HTMLDivElement | null>(null);

  const compact = windowWidth < EDITOR_COMPACT_BREAKPOINT;
  const iconOnly = windowWidth < EDITOR_NARROW_BREAKPOINT;
  const collapsedHeaders = iconOnly || manualCollapsedHeaders;
  const trackWidthPx = Math.max(600, Math.ceil(totalDuration * pxPerSec) + 120);

  const timelineZoomRatio =
    scrollMetrics.clientWidth > 0 ? trackWidthPx / scrollMetrics.clientWidth : 1;
  const overviewVisible = timelineZoomRatio > 1.01;

  const heights = computeTimelineTrackHeights(panelHeight, overviewVisible, compact);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const sync = () => {
      setScrollMetrics({ left: el.scrollLeft, clientWidth: el.clientWidth });
    };
    sync();
    el.addEventListener('scroll', sync, { passive: true });
    const ro = new ResizeObserver(sync);
    ro.observe(el);
    return () => {
      el.removeEventListener('scroll', sync);
      ro.disconnect();
    };
  }, [scrollRef, trackWidthPx, collapsedHeaders]);

  // Ctrl + wheel anchor-preserving zoom (passive: false so preventDefault works).
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey || modalOpen) return;
      e.preventDefault();
      const rect = el.getBoundingClientRect();
      const anchorOffsetX = e.clientX - rect.left;
      const factor = e.deltaY < 0 ? 1.12 : 1 / 1.12;
      const next = Math.min(MAX_PX_PER_SEC, Math.max(MIN_PX_PER_SEC, pxPerSec * factor));
      onZoomChange(Math.round(next * 10) / 10, anchorOffsetX);
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, [scrollRef, modalOpen, pxPerSec, onZoomChange]);

  const collectAnchors = (excludeZoomId?: string, includePlayhead = true): number[] => {
    const anchors = new Set<number>([0, totalDuration]);
    if (includePlayhead) {
      anchors.add(getCurrentTime());
    }
    for (const seg of segments) {
      anchors.add(seg.outputStart);
      anchors.add(seg.outputEnd);
    }
    if (project) {
      for (const m of project.markers) {
        anchors.add(m.time);
      }
      for (const z of project.zooms) {
        if (z.id !== excludeZoomId) {
          anchors.add(z.startTime);
          anchors.add(z.endTime);
        }
      }
    }
    return Array.from(anchors);
  };

  const clientXToTime = (
    clientX: number,
    bypassSnap: boolean,
    excludeZoomId?: string,
    includePlayhead = true,
  ): number => {
    const el = tracksRef.current;
    if (!el) return 0;
    const rect = el.getBoundingClientRect();
    const raw = Math.max(0, (clientX - rect.left) / pxPerSec);
    const clamped = Math.min(raw, totalDuration);
    return snapTimelineTime(
      clamped,
      collectAnchors(excludeZoomId, includePlayhead),
      pxPerSec,
      snapEnabled,
      bypassSnap,
    );
  };

  const handlePanelResizeDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const startY = e.clientY;
    const startH = panelHeight;
    const onMove = (ev: PointerEvent) => {
      const next = Math.min(maxPanelHeight, Math.max(150, startH + (startY - ev.clientY)));
      onPanelHeightChange(Math.round(next));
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

  const handleRulerPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!project) return;
    onSeek(clientXToTime(e.clientX, e.altKey, undefined, false));
    const onMove = (ev: PointerEvent) => {
      onSeek(clientXToTime(ev.clientX, ev.altKey, undefined, false));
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

  const handleZoomEdgePointerDown = (
    e: React.PointerEvent<HTMLDivElement>,
    zoom: ZoomClip,
    edge: 'start' | 'end',
  ) => {
    e.stopPropagation();
    e.preventDefault();
    onSelect({ kind: 'zoom', id: zoom.id });
    onBeginTransaction();

    const applyEdge = (clientX: number, altKey: boolean) => {
      const candidate = clientXToTime(clientX, altKey, zoom.id);
      onUpdateLive((prev) => {
        const updated = resizeZoomClip(prev, zoom.id, edge, candidate);
        if (updated) {
          const z = updated.zooms.find((item) => item.id === zoom.id);
          if (z) {
            onPillUpdate({
              label: edge === 'start' ? '缩放起点' : '缩放终点',
              value: `${formatTimecode(edge === 'start' ? z.startTime : z.endTime)} · ${(z.endTime - z.startTime).toFixed(2)}s`,
            });
          }
          return updated;
        }
        return prev;
      });
    };

    const onMove = (ev: PointerEvent) => applyEdge(ev.clientX, ev.altKey);
    const finish = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish);
      onCommitTransaction();
      onPillUpdate(null);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', finish, { once: true });
    window.addEventListener('pointercancel', finish, { once: true });
  };

  const handleOverviewPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    const track = overviewTrackRef.current;
    const scroller = scrollRef.current;
    if (!track || !scroller) return;
    const updateScroll = (clientX: number) => {
      const rect = track.getBoundingClientRect();
      const ratio = Math.min(1, Math.max(0, (clientX - rect.left) / Math.max(1, rect.width)));
      const maxScroll = Math.max(0, trackWidthPx - scroller.clientWidth);
      scroller.scrollLeft = Math.min(maxScroll, Math.max(0, ratio * trackWidthPx - scroller.clientWidth / 2));
    };
    updateScroll(e.clientX);
    const onMove = (ev: PointerEvent) => updateScroll(ev.clientX);
    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp, { once: true });
    window.addEventListener('pointercancel', onUp, { once: true });
  };

  const tickStepSec = pxPerSec >= 80 ? 1 : pxPerSec >= 48 ? 2 : 5;
  const ticks = useMemo(() => {
    const list: number[] = [];
    const maxSec = Math.ceil(totalDuration);
    for (let t = 0; t <= maxSec; t += tickStepSec) {
      list.push(t);
    }
    return list;
  }, [totalDuration, tickStepSec]);

  const thumbWidthPct = Math.min(100, (scrollMetrics.clientWidth / Math.max(1, trackWidthPx)) * 100);
  const thumbLeftPct = Math.min(
    100 - thumbWidthPct,
    (scrollMetrics.left / Math.max(1, trackWidthPx)) * 100,
  );

  return (
    <section
      className="timeline-panel"
      style={{ height: panelHeight }}
      data-icon-only={iconOnly}
      data-compact={compact}
      aria-label="时间线"
    >
      <div
        className="timeline-resize-handle"
        onPointerDown={handlePanelResizeDown}
        onDoubleClick={onPanelHeightReset}
        title="拖拽调整时间线高度，双击恢复默认"
        aria-hidden="true"
      />

      <div className="timeline-toolbar">
        <div className="editor-topbar-group">
          <div className="segmented-control timeline-seg">
            <button
              type="button"
              className="segmented-item"
              data-active={tool === 'select'}
              onClick={() => onSetTool('select')}
              aria-label="选择工具"
              title="选择工具"
            >
              <svg viewBox="0 0 16 16" className="tb-icon" aria-hidden="true">
                <path d="M3.5 2.5L12 8.2l-3.8.7L6.5 12.8z" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinejoin="round" />
              </svg>
              <span className="tb-label">选择</span>
            </button>
            <button
              type="button"
              className="segmented-item"
              data-active={tool === 'razor'}
              onClick={() => onSetTool(tool === 'razor' ? 'select' : 'razor')}
              aria-label="切割工具 (B)"
              title="切割工具 (B)"
            >
              <svg viewBox="0 0 16 16" className="tb-icon" aria-hidden="true">
                <circle cx="4.5" cy="11.5" r="2" fill="none" stroke="currentColor" strokeWidth="1.3" />
                <circle cx="11.5" cy="11.5" r="2" fill="none" stroke="currentColor" strokeWidth="1.3" />
                <line x1="6" y1="10" x2="11" y2="3" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
                <line x1="10" y1="10" x2="5" y2="3" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
              </svg>
              <span className="tb-label">切割</span>
              <kbd className="tb-kbd">B</kbd>
            </button>
          </div>

          <button
            type="button"
            className="tb-btn"
            disabled={!project}
            onClick={onSplitAtPlayhead}
            aria-label="在播放头处分段"
            title="在播放头处分段"
          >
            <svg viewBox="0 0 16 16" className="tb-icon" aria-hidden="true">
              <line x1="8" y1="2.5" x2="8" y2="13.5" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
              <path d="M5.5 5.5L3 8l2.5 2.5M10.5 5.5L13 8l-2.5 2.5" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
            <span className="tb-label">分段</span>
          </button>
          <button
            type="button"
            className="tb-btn"
            disabled={!selection}
            onClick={onDeleteSelected}
            aria-label="删除选中项 (Delete)"
            title="删除选中项 (Delete)"
          >
            <svg viewBox="0 0 16 16" className="tb-icon" aria-hidden="true">
              <path d="M3.5 4.5h9M6 4.5V3h4v1.5M5 4.5l.6 8.5h4.8l.6-8.5" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
            <span className="tb-label">删除</span>
            <kbd className="tb-kbd">Delete</kbd>
          </button>
          <button
            type="button"
            className="tb-btn"
            disabled={!project}
            onClick={onAddMarker}
            aria-label="在播放头添加标记 (M)"
            title="在播放头添加标记 (M)"
          >
            <svg viewBox="0 0 16 16" className="tb-icon" aria-hidden="true">
              <path d="M4.5 2.5v11M4.5 3h7l-1.8 2.8L11.5 8.5h-7" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
            <span className="tb-label">标记</span>
            <kbd className="tb-kbd">M</kbd>
          </button>
        </div>

        <div className="tb-spacer" />

        <div className="editor-topbar-group">
          <div className="segmented-control timeline-seg">
            <button
              type="button"
              className="segmented-item"
              data-active={viewMode === 'video'}
              onClick={() => onSetViewMode('video')}
              aria-label="画面模式"
              title="画面模式"
            >
              <svg viewBox="0 0 16 16" className="tb-icon" aria-hidden="true">
                <rect x="2.2" y="3.2" width="11.6" height="9.6" rx="1.8" fill="none" stroke="currentColor" strokeWidth="1.3" />
                <path d="M2.5 10.5l3.2-3 2.6 2.3 1.8-1.6 3.4 2.8" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinejoin="round" />
              </svg>
              <span className="tb-label">画面</span>
            </button>
            <button
              type="button"
              className="segmented-item"
              data-active={viewMode === 'waveform'}
              onClick={() => onSetViewMode('waveform')}
              aria-label="波形模式"
              title="波形模式"
            >
              <svg viewBox="0 0 16 16" className="tb-icon" aria-hidden="true">
                <path d="M2 8h2l1.4-4 2.2 8 2.2-6 1.6 3.5L13 8h1" fill="none" stroke="currentColor" strokeWidth="1.35" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
              <span className="tb-label">波形</span>
            </button>
          </div>

          <button
            type="button"
            className="tb-btn"
            data-active={snapEnabled}
            onClick={onToggleSnap}
            aria-label="边缘磁吸"
            title="边缘磁吸（按住 Alt 拖拽临时绕过）"
          >
            <svg viewBox="0 0 16 16" className="tb-icon" aria-hidden="true">
              <path d="M4 3v5a4 4 0 008 0V3" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
            </svg>
            <span className="tb-label">吸附</span>
          </button>

          <button
            type="button"
            className="tb-btn"
            disabled={!project}
            onClick={onAutoPlanZooms}
            aria-label="自动规划缩放"
            title="自动规划缩放"
          >
            <svg viewBox="0 0 16 16" className="tb-icon" aria-hidden="true">
              <path d="M8 2l1.4 3.6L13 7l-3.6 1.4L8 12l-1.4-3.6L3 7l3.6-1.4z" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
            </svg>
            <span className="tb-label">自动规划缩放</span>
          </button>

          <div className="timeline-zoom-group">
            <button
              type="button"
              className="editor-icon-btn editor-icon-btn-sm"
              onClick={() => onZoomChange(Math.max(MIN_PX_PER_SEC, pxPerSec - 8))}
              aria-label="缩小时间线"
              title="缩小时间线"
            >
              −
            </button>
            <input
              type="range"
              className="editor-slider timeline-zoom-slider"
              min={MIN_PX_PER_SEC}
              max={MAX_PX_PER_SEC}
              step={1}
              value={pxPerSec}
              aria-label="时间线缩放比例"
              onChange={(e) => onZoomChange(Number(e.target.value))}
            />
            <button
              type="button"
              className="editor-icon-btn editor-icon-btn-sm"
              onClick={() => onZoomChange(Math.min(MAX_PX_PER_SEC, pxPerSec + 8))}
              aria-label="放大时间线"
              title="放大时间线"
            >
              +
            </button>
          </div>
        </div>
      </div>

      <div className="timeline-body">
        <div
          className="timeline-headers"
          data-collapsed={collapsedHeaders}
          onClick={() => {
            if (!iconOnly) setManualCollapsedHeaders((v) => !v);
          }}
          title={collapsedHeaders ? '展开轨道头' : '折叠轨道头'}
        >
          <div className="timeline-header-ruler" style={{ height: heights.rulerHeight }} />
          <div className="timeline-header-row timeline-header-marker" style={{ height: heights.markerHeight }}>
            <span className="track-hdr-icon" aria-hidden="true">⚑</span>
            {!collapsedHeaders ? <span>标记</span> : null}
          </div>
          <div className="timeline-header-row timeline-header-video" style={{ height: heights.videoHeight }}>
            <span className="track-hdr-icon" aria-hidden="true">▣</span>
            {!collapsedHeaders ? <span>主视频</span> : null}
          </div>
          <div className="timeline-header-row timeline-header-zoom" style={{ height: heights.zoomHeight }}>
            <span className="track-hdr-icon" aria-hidden="true">⊕</span>
            {!collapsedHeaders ? <span>缩放</span> : null}
          </div>
        </div>

        <div ref={scrollRef} className="timeline-scroll">
          <div
            ref={tracksRef}
            className="timeline-tracks"
            style={{ width: trackWidthPx }}
          >
            <div
              className="timeline-ruler"
              style={{ height: heights.rulerHeight }}
              onPointerDown={handleRulerPointerDown}
            >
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

            <div className="timeline-track-marker" style={{ height: heights.markerHeight }}>
              {(project?.markers ?? []).map((marker: Marker) => (
                <button
                  key={marker.id}
                  type="button"
                  className="timeline-marker-pin"
                  data-selected={selection?.kind === 'marker' && selection.id === marker.id}
                  style={{ left: marker.time * pxPerSec }}
                  title={`${marker.label} (${formatTimecode(marker.time)})`}
                  onClick={(e) => {
                    e.stopPropagation();
                    onSelect({ kind: 'marker', id: marker.id });
                    onSeek(marker.time);
                  }}
                >
                  <span className="timeline-marker-dot" />
                  <span className="timeline-marker-text">{marker.label}</span>
                </button>
              ))}
            </div>

            <div
              className="timeline-track-video"
              style={{ height: heights.videoHeight }}
              data-tool={tool}
            >
              {segments.map((seg) => {
                const clipWidth = Math.max(4, seg.duration * pxPerSec);
                return (
                  <div
                    key={seg.clipId}
                    className="timeline-clip"
                    data-selected={selection?.kind === 'clip' && selection.id === seg.clipId}
                    style={{
                      left: seg.outputStart * pxPerSec,
                      width: clipWidth,
                    }}
                    onClick={(e) => {
                      e.stopPropagation();
                      if (tool === 'razor') {
                        const splitTime = clientXToTime(e.clientX, e.altKey);
                        onSplitClipAt(seg.clipId, splitTime);
                      } else {
                        onSelect({ kind: 'clip', id: seg.clipId });
                      }
                    }}
                  >
                    <span className="timeline-clip-label">{seg.label}</span>
                    <span className="timeline-clip-dur font-mono">{seg.duration.toFixed(2)}s</span>
                    {viewMode === 'waveform' && waveformPeaks && project ? (
                      <div className="timeline-clip-waveform-band">
                        <ClipWaveform
                          peaks={waveformPeaks}
                          sourceDuration={project.sourceMedia.durationSec}
                          sourceStart={seg.sourceStart}
                          sourceEnd={seg.sourceEnd}
                          clipWidthPx={clipWidth}
                        />
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>

            <div className="timeline-track-zoom" style={{ height: heights.zoomHeight }}>
              {(project?.zooms ?? []).map((zoom) => (
                <div
                  key={zoom.id}
                  className="timeline-zoom-clip"
                  data-selected={selection?.kind === 'zoom' && selection.id === zoom.id}
                  style={{
                    left: zoom.startTime * pxPerSec,
                    width: Math.max(8, (zoom.endTime - zoom.startTime) * pxPerSec),
                  }}
                  onClick={(e) => {
                    e.stopPropagation();
                    onSelect({ kind: 'zoom', id: zoom.id });
                  }}
                >
                  <div
                    className="timeline-zoom-handle timeline-zoom-handle-left"
                    onPointerDown={(e) => handleZoomEdgePointerDown(e, zoom, 'start')}
                    aria-hidden="true"
                  />
                  <span className="timeline-zoom-label tabular-nums">
                    {zoom.scale.toFixed(2)}x · {zoom.mode === 'auto' ? '自动' : '固定'}
                  </span>
                  <div
                    className="timeline-zoom-handle timeline-zoom-handle-right"
                    onPointerDown={(e) => handleZoomEdgePointerDown(e, zoom, 'end')}
                    aria-hidden="true"
                  />
                </div>
              ))}
            </div>

            <div ref={playheadRef} className="timeline-playhead" />
          </div>
        </div>
      </div>

      <div
        className="timeline-overview"
        data-visible={overviewVisible}
        style={{ height: heights.overviewHeight }}
      >
        <div
          className="timeline-overview-spacer"
          style={{ width: collapsedHeaders ? 52 : 112 }}
        />
        <div
          ref={overviewTrackRef}
          className="timeline-overview-track"
          onPointerDown={handleOverviewPointerDown}
          title="拖拽快速定位时间线视口"
        >
          <div
            className="timeline-overview-thumb"
            style={{ left: `${thumbLeftPct}%`, width: `${thumbWidthPct}%` }}
          />
        </div>
      </div>
    </section>
  );
}

import { useEffect, useRef, useState } from 'react';
import {
  ASPECT_RATIO_OPTIONS,
  BACKGROUND_IDS,
  BACKGROUND_LABELS,
  type CanvasPillState,
  FRAME_STYLE_LABELS,
  formatTimecode,
  type InspectorRoute,
  type InspectorSection,
} from '../core/editorWorkbench';
import type { CursorRenderStyle, FrameStyle, ProjectSchema, ZoomEasing } from '../core/types';
import { BACKGROUND_STOPS } from '../renderer/compositeRenderer';
import { EditorSlider, EditorToggle } from './EditorControls';

export const DEFAULT_INSPECTOR_WIDTH = 286;
export const MIN_INSPECTOR_WIDTH = 280;
export const MAX_INSPECTOR_WIDTH = 380;

const SECTION_TITLES: Record<InspectorSection, string> = {
  background: '背景',
  layout: '布局',
  frame: '样机',
  cursor: '光标',
  audio: '声音',
  zoom: '运镜',
};

const CURSOR_STYLE_LABELS: Record<CursorRenderStyle, string> = {
  system: '系统箭头',
  dot: '聚光圆点',
  hidden: '隐藏',
};

const ZOOM_EASING_LABELS: Record<ZoomEasing, string> = {
  spring: '弹簧',
  cubic: '平滑',
  linear: '线性',
};

export interface InspectorPanelProps {
  project: ProjectSchema | null;
  route: InspectorRoute;
  width: number;
  resizable: boolean;
  onWidthChange: (next: number) => void;
  onRouteChange: (next: InspectorRoute) => void;
  onBeginTransaction: () => void;
  onUpdateLive: (updater: (prev: ProjectSchema) => ProjectSchema) => void;
  onCommitTransaction: () => void;
  onApplyStep: (updater: (prev: ProjectSchema) => ProjectSchema) => void;
  onAutoPlanZooms: () => void;
  onDeleteZoom: (zoomId: string) => void;
  onPillUpdate: (pill: CanvasPillState | null) => void;
}

function SectionIcon({ section }: { section: InspectorSection }) {
  switch (section) {
    case 'background':
      return (
        <svg viewBox="0 0 16 16" className="inspector-row-icon" aria-hidden="true">
          <rect x="2" y="2" width="12" height="12" rx="3" fill="none" stroke="currentColor" strokeWidth="1.4" />
          <path d="M2 11l3.5-3.5L8.5 10.5l2-2L14 12" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
        </svg>
      );
    case 'layout':
      return (
        <svg viewBox="0 0 16 16" className="inspector-row-icon" aria-hidden="true">
          <rect x="2" y="3" width="12" height="10" rx="2" fill="none" stroke="currentColor" strokeWidth="1.4" />
          <rect x="4.5" y="5.5" width="7" height="5" rx="1" fill="none" stroke="currentColor" strokeWidth="1.2" />
        </svg>
      );
    case 'frame':
      return (
        <svg viewBox="0 0 16 16" className="inspector-row-icon" aria-hidden="true">
          <rect x="2" y="2.5" width="12" height="11" rx="2" fill="none" stroke="currentColor" strokeWidth="1.4" />
          <line x1="2" y1="6" x2="14" y2="6" stroke="currentColor" strokeWidth="1.2" />
        </svg>
      );
    case 'cursor':
      return (
        <svg viewBox="0 0 16 16" className="inspector-row-icon" aria-hidden="true">
          <path d="M3.5 2.5L12 8.2l-3.8.7L6.5 12.8z" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinejoin="round" />
        </svg>
      );
    case 'audio':
      return (
        <svg viewBox="0 0 16 16" className="inspector-row-icon" aria-hidden="true">
          <path d="M2.5 6.2h2.8l3.2-2.7v9l-3.2-2.7H2.5z" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinejoin="round" />
          <path d="M11 5.5a3.5 3.5 0 010 5" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
        </svg>
      );
    case 'zoom':
      return (
        <svg viewBox="0 0 16 16" className="inspector-row-icon" aria-hidden="true">
          <circle cx="7" cy="7" r="4.2" fill="none" stroke="currentColor" strokeWidth="1.4" />
          <line x1="10.2" y1="10.2" x2="13.5" y2="13.5" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
        </svg>
      );
  }
}

export function InspectorPanel({
  project,
  route,
  width,
  resizable,
  onWidthChange,
  onRouteChange,
  onBeginTransaction,
  onUpdateLive,
  onCommitTransaction,
  onApplyStep,
  onAutoPlanZooms,
  onDeleteZoom,
  onPillUpdate,
}: InspectorPanelProps) {
  const prevDepthRef = useRef<number>(route.kind === 'overview' ? 0 : 1);
  const [swapDir, setSwapDir] = useState<'forward' | 'back' | 'none'>('none');

  useEffect(() => {
    const nextDepth = route.kind === 'overview' ? 0 : 1;
    if (nextDepth > prevDepthRef.current) {
      setSwapDir('forward');
    } else if (nextDepth < prevDepthRef.current) {
      setSwapDir('back');
    }
    prevDepthRef.current = nextDepth;
    // Clear canvas parameter pill when navigating between inspector pages.
    onPillUpdate(null);
  }, [route, onPillUpdate]);

  const handleResizePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!resizable) return;
    e.preventDefault();
    const startX = e.clientX;
    const startW = width;
    const onMove = (ev: PointerEvent) => {
      const next = Math.min(MAX_INSPECTOR_WIDTH, Math.max(MIN_INSPECTOR_WIDTH, startW + (startX - ev.clientX)));
      onWidthChange(Math.round(next));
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

  const effectiveWidth = resizable ? width : DEFAULT_INSPECTOR_WIDTH;

  const routeKey =
    route.kind === 'overview'
      ? 'overview'
      : route.kind === 'section'
        ? `section-${route.section}`
        : `zoom-${route.clipId}`;

  const activeZoom =
    project && route.kind === 'zoomClip'
      ? project.zooms.find((z) => z.id === route.clipId) ?? null
      : null;

  const renderOverview = (p: ProjectSchema) => {
    const groups: readonly (readonly { section: InspectorSection; summary: string }[])[] = [
      [
        { section: 'background', summary: BACKGROUND_LABELS[p.appearance.backgroundId] },
        { section: 'layout', summary: `${p.appearance.aspectRatio} · ${p.appearance.padding}px` },
        { section: 'frame', summary: FRAME_STYLE_LABELS[p.appearance.frameStyle] },
      ],
      [
        { section: 'cursor', summary: CURSOR_STYLE_LABELS[p.cursor.style] },
        { section: 'audio', summary: p.audioMix.duckingEnabled ? '已开压低' : `${Math.round(p.audioMix.systemVolume)}%` },
      ],
      [
        { section: 'zoom', summary: `${p.zooms.length} 段` },
      ],
    ];

    return (
      <div className="inspector-overview">
        {groups.map((group, gIdx) => (
          <div key={gIdx} className="inspector-group">
            {group.map((item) => (
              <button
                key={item.section}
                type="button"
                className="inspector-nav-row"
                onClick={() => onRouteChange({ kind: 'section', section: item.section })}
              >
                <span className="inspector-nav-left">
                  <SectionIcon section={item.section} />
                  <span>{SECTION_TITLES[item.section]}</span>
                </span>
                <span className="inspector-nav-right">
                  <span className="inspector-nav-summary">{item.summary}</span>
                  <span className="inspector-nav-chevron" aria-hidden="true">›</span>
                </span>
              </button>
            ))}
          </div>
        ))}
      </div>
    );
  };

  const renderSection = (p: ProjectSchema, section: InspectorSection) => {
    switch (section) {
      case 'background':
        return (
          <div className="inspector-swatch-grid">
            {BACKGROUND_IDS.map((id) => {
              const stops = BACKGROUND_STOPS[id];
              return (
                <button
                  key={id}
                  type="button"
                  className="inspector-swatch"
                  data-active={p.appearance.backgroundId === id}
                  onClick={() =>
                    onApplyStep((prev) => ({
                      ...prev,
                      appearance: { ...prev.appearance, backgroundId: id },
                    }))
                  }
                >
                  <span
                    className="inspector-swatch-preview"
                    style={{
                      background: `linear-gradient(135deg, ${stops[0]}, ${stops[1]} 50%, ${stops[2]})`,
                    }}
                  />
                  <span className="inspector-swatch-label">{BACKGROUND_LABELS[id]}</span>
                </button>
              );
            })}
          </div>
        );

      case 'layout':
        return (
          <div className="inspector-fields">
            <div className="inspector-field-group">
              <span className="inspector-field-title">画布比例</span>
              <div className="segmented-control">
                {ASPECT_RATIO_OPTIONS.map((ratio) => (
                  <button
                    key={ratio}
                    type="button"
                    className="segmented-item font-mono"
                    data-active={p.appearance.aspectRatio === ratio}
                    onClick={() =>
                      onApplyStep((prev) => ({
                        ...prev,
                        appearance: { ...prev.appearance, aspectRatio: ratio },
                      }))
                    }
                  >
                    {ratio}
                  </button>
                ))}
              </div>
            </div>

            <EditorSlider
              label="画面留白"
              value={p.appearance.padding}
              min={0}
              max={110}
              step={1}
              unit="px"
              onDragStart={onBeginTransaction}
              onDragEnd={onCommitTransaction}
              onChange={(padding) =>
                onUpdateLive((prev) => ({ ...prev, appearance: { ...prev.appearance, padding } }))
              }
              onCommit={(padding) =>
                onApplyStep((prev) => ({ ...prev, appearance: { ...prev.appearance, padding } }))
              }
              onPillUpdate={onPillUpdate}
            />

            <EditorSlider
              label="窗口圆角"
              value={p.appearance.cornerRadius}
              min={0}
              max={32}
              step={1}
              unit="px"
              onDragStart={onBeginTransaction}
              onDragEnd={onCommitTransaction}
              onChange={(cornerRadius) =>
                onUpdateLive((prev) => ({ ...prev, appearance: { ...prev.appearance, cornerRadius } }))
              }
              onCommit={(cornerRadius) =>
                onApplyStep((prev) => ({ ...prev, appearance: { ...prev.appearance, cornerRadius } }))
              }
              onPillUpdate={onPillUpdate}
            />

            <EditorSlider
              label="阴影深度"
              value={p.appearance.shadowIntensity}
              min={0}
              max={80}
              step={1}
              unit="%"
              onDragStart={onBeginTransaction}
              onDragEnd={onCommitTransaction}
              onChange={(shadowIntensity) =>
                onUpdateLive((prev) => ({
                  ...prev,
                  appearance: { ...prev.appearance, shadowIntensity },
                }))
              }
              onCommit={(shadowIntensity) =>
                onApplyStep((prev) => ({
                  ...prev,
                  appearance: { ...prev.appearance, shadowIntensity },
                }))
              }
              onPillUpdate={onPillUpdate}
            />
          </div>
        );

      case 'frame':
        return (
          <div className="inspector-fields">
            <span className="inspector-field-title">样机外框</span>
            <div className="inspector-radio-list">
              {(['none', 'win11', 'browser'] as const).map((style: FrameStyle) => (
                <button
                  key={style}
                  type="button"
                  className="inspector-radio-card"
                  data-active={p.appearance.frameStyle === style}
                  onClick={() =>
                    onApplyStep((prev) => ({
                      ...prev,
                      appearance: { ...prev.appearance, frameStyle: style },
                    }))
                  }
                >
                  <span>{FRAME_STYLE_LABELS[style]}</span>
                  <span className="inspector-radio-dot" aria-hidden="true" />
                </button>
              ))}
            </div>
          </div>
        );

      case 'cursor':
        return (
          <div className="inspector-fields">
            <div className="inspector-field-group">
              <span className="inspector-field-title">光标样式</span>
              <div className="segmented-control">
                {(['system', 'dot', 'hidden'] as const).map((style) => (
                  <button
                    key={style}
                    type="button"
                    className="segmented-item"
                    data-active={p.cursor.style === style}
                    onClick={() =>
                      onApplyStep((prev) => ({ ...prev, cursor: { ...prev.cursor, style } }))
                    }
                  >
                    {CURSOR_STYLE_LABELS[style]}
                  </button>
                ))}
              </div>
            </div>

            <EditorSlider
              label="光标倍率"
              value={p.cursor.scale}
              min={0.8}
              max={2.4}
              step={0.05}
              decimals={2}
              formatValue={(v) => `${v.toFixed(2)}×`}
              onDragStart={onBeginTransaction}
              onDragEnd={onCommitTransaction}
              onChange={(scale) =>
                onUpdateLive((prev) => ({ ...prev, cursor: { ...prev.cursor, scale } }))
              }
              onCommit={(scale) =>
                onApplyStep((prev) => ({ ...prev, cursor: { ...prev.cursor, scale } }))
              }
              onPillUpdate={onPillUpdate}
            />

            <EditorSlider
              label="轨迹平滑"
              value={p.cursor.smoothness}
              min={0}
              max={1}
              step={0.05}
              displayScale={100}
              decimals={0}
              unit="%"
              onDragStart={onBeginTransaction}
              onDragEnd={onCommitTransaction}
              onChange={(smoothness) =>
                onUpdateLive((prev) => ({ ...prev, cursor: { ...prev.cursor, smoothness } }))
              }
              onCommit={(smoothness) =>
                onApplyStep((prev) => ({ ...prev, cursor: { ...prev.cursor, smoothness } }))
              }
              onPillUpdate={onPillUpdate}
            />

            <EditorToggle
              label="点击涟漪反馈"
              checked={p.cursor.clickRipple}
              onChange={(clickRipple) =>
                onApplyStep((prev) => ({ ...prev, cursor: { ...prev.cursor, clickRipple } }))
              }
            />

            <EditorToggle
              label="静止 2 秒自动隐藏"
              checked={p.cursor.autoHideIdle}
              onChange={(autoHideIdle) =>
                onApplyStep((prev) => ({ ...prev, cursor: { ...prev.cursor, autoHideIdle } }))
              }
            />
          </div>
        );

      case 'audio':
        return (
          <div className="inspector-fields">
            <EditorSlider
              label="系统声音"
              value={p.audioMix.systemVolume}
              min={0}
              max={150}
              step={1}
              unit="%"
              onDragStart={onBeginTransaction}
              onDragEnd={onCommitTransaction}
              onChange={(systemVolume) =>
                onUpdateLive((prev) => ({ ...prev, audioMix: { ...prev.audioMix, systemVolume } }))
              }
              onCommit={(systemVolume) =>
                onApplyStep((prev) => ({ ...prev, audioMix: { ...prev.audioMix, systemVolume } }))
              }
              onPillUpdate={onPillUpdate}
            />

            <EditorSlider
              label="麦克风人声"
              value={p.audioMix.micVolume}
              min={0}
              max={150}
              step={1}
              unit="%"
              onDragStart={onBeginTransaction}
              onDragEnd={onCommitTransaction}
              onChange={(micVolume) =>
                onUpdateLive((prev) => ({ ...prev, audioMix: { ...prev.audioMix, micVolume } }))
              }
              onCommit={(micVolume) =>
                onApplyStep((prev) => ({ ...prev, audioMix: { ...prev.audioMix, micVolume } }))
              }
              onPillUpdate={onPillUpdate}
            />

            <EditorToggle
              label="人声说话自动压低系统音"
              checked={p.audioMix.duckingEnabled}
              onChange={(duckingEnabled) =>
                onApplyStep((prev) => ({ ...prev, audioMix: { ...prev.audioMix, duckingEnabled } }))
              }
            />
          </div>
        );

      case 'zoom':
        return (
          <div className="inspector-fields">
            <EditorToggle
              label="屏幕 3D 透视"
              checked={p.appearance.tilt3D}
              onChange={(tilt3D) =>
                onApplyStep((prev) => ({ ...prev, appearance: { ...prev.appearance, tilt3D } }))
              }
            />

            <div className="inspector-info-row">
              <span className="inspector-field-title">当前缩放块</span>
              <span className="font-mono">{p.zooms.length} 段</span>
            </div>

            <button
              type="button"
              className="recorder-btn inspector-full-btn"
              onClick={onAutoPlanZooms}
            >
              按点击轨迹重新规划
            </button>

            <p className="inspector-hint">
              点击时间线缩放轨上的缩放块可进入单段参数设置，拖拽其左右边缘可调整起止时间。
            </p>
          </div>
        );
    }
  };

  const renderZoomClip = () => {
    if (!activeZoom) {
      return <p className="inspector-hint">当前缩放块已不存在。</p>;
    }
    const updateZoomLive = (patch: Partial<typeof activeZoom>) =>
      onUpdateLive((prev) => ({
        ...prev,
        zooms: prev.zooms.map((z) => (z.id === activeZoom.id ? { ...z, ...patch } : z)),
      }));
    const updateZoomStep = (patch: Partial<typeof activeZoom>) =>
      onApplyStep((prev) => ({
        ...prev,
        zooms: prev.zooms.map((z) => (z.id === activeZoom.id ? { ...z, ...patch } : z)),
      }));

    return (
      <div className="inspector-fields">
        <div className="inspector-info-row font-mono">
          <span>
            {formatTimecode(activeZoom.startTime)} — {formatTimecode(activeZoom.endTime)}
          </span>
          <span>{(activeZoom.endTime - activeZoom.startTime).toFixed(2)}s</span>
        </div>

        <EditorSlider
          label="放大倍率"
          value={activeZoom.scale}
          min={1.15}
          max={2.5}
          step={0.05}
          decimals={2}
          formatValue={(v) => `${v.toFixed(2)}×`}
          onDragStart={onBeginTransaction}
          onDragEnd={onCommitTransaction}
          onChange={(scale) => updateZoomLive({ scale })}
          onCommit={(scale) => updateZoomStep({ scale })}
          onPillUpdate={onPillUpdate}
        />

        <div className="inspector-field-group">
          <span className="inspector-field-title">焦点模式</span>
          <div className="segmented-control">
            <button
              type="button"
              className="segmented-item"
              data-active={activeZoom.mode === 'auto'}
              onClick={() => updateZoomStep({ mode: 'auto' })}
            >
              自动跟随
            </button>
            <button
              type="button"
              className="segmented-item"
              data-active={activeZoom.mode === 'fixed'}
              onClick={() => updateZoomStep({ mode: 'fixed' })}
            >
              固定焦点
            </button>
          </div>
        </div>

        {activeZoom.mode === 'fixed' ? (
          <div className="inspector-focus-box">
            <div className="inspector-info-row">
              <span className="inspector-field-title">焦点坐标</span>
              <span className="font-mono">
                X {Math.round(activeZoom.focus.x * 100)}% · Y {Math.round(activeZoom.focus.y * 100)}%
              </span>
            </div>
            <p className="inspector-hint">可在中央画布上直接按住拖拽调整固定焦点位置。</p>
          </div>
        ) : null}

        <div className="inspector-field-group">
          <span className="inspector-field-title">缓动曲线</span>
          <div className="segmented-control">
            {(['spring', 'cubic', 'linear'] as const).map((easing) => (
              <button
                key={easing}
                type="button"
                className="segmented-item"
                data-active={activeZoom.easing === easing}
                onClick={() => updateZoomStep({ easing })}
              >
                {ZOOM_EASING_LABELS[easing]}
              </button>
            ))}
          </div>
        </div>

        <button
          type="button"
          className="inspector-delete-btn"
          onClick={() => onDeleteZoom(activeZoom.id)}
        >
          删除缩放块
        </button>
      </div>
    );
  };

  return (
    <aside
      className="editor-inspector"
      style={{ width: effectiveWidth }}
      aria-label="属性检查器"
    >
      {resizable ? (
        <div
          className="inspector-resize-handle"
          onPointerDown={handleResizePointerDown}
          onDoubleClick={() => onWidthChange(DEFAULT_INSPECTOR_WIDTH)}
          title="拖拽调整宽度，双击恢复默认"
          aria-hidden="true"
        />
      ) : null}

      <div className="inspector-header">
        {route.kind === 'overview' ? (
          <>
            <h2 className="inspector-title">设置</h2>
            <span className="inspector-scope-pill">全片</span>
          </>
        ) : (
          <>
            <button
              type="button"
              className="inspector-back-btn"
              onClick={() => onRouteChange({ kind: 'overview' })}
              aria-label="返回设置总览"
            >
              ‹
            </button>
            <h2 className="inspector-subtitle">
              {route.kind === 'section' ? SECTION_TITLES[route.section] : '缩放片段设置'}
            </h2>
            {route.kind === 'section' ? <span className="inspector-scope-pill">全片</span> : null}
          </>
        )}
      </div>

      <div className="inspector-body">
        {!project ? (
          <p className="inspector-hint">加载工程后可调整外观与运镜参数。</p>
        ) : (
          <div key={routeKey} className="inspector-page" data-swap={swapDir}>
            {route.kind === 'overview'
              ? renderOverview(project)
              : route.kind === 'section'
                ? renderSection(project, route.section)
                : renderZoomClip()}
          </div>
        )}
      </div>
    </aside>
  );
}

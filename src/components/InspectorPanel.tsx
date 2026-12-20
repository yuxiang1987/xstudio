import { useEffect, useRef, useState } from 'react';
import {
  ASPECT_RATIO_OPTIONS,
  ASPECT_RATIO_SHORT_LABELS,
  BACKGROUND_IDS,
  BACKGROUND_LABELS,
  type CanvasPillState,
  FRAME_STYLE_LABELS,
  formatTimecode,
  type InspectorRoute,
  type InspectorSection,
} from '../core/editorWorkbench';
import type {
  CursorClickEffect,
  CursorRenderStyle,
  FrameStyle,
  ProjectSchema,
  ZoomEasing,
} from '../core/types';
import {
  BACKGROUND_STOPS,
  DEFAULT_BORDER_COLOR,
  MAX_BORDER_WIDTH,
} from '../renderer/compositeRenderer';
import { EditorSlider, EditorToggle } from './EditorControls';

export const DEFAULT_INSPECTOR_WIDTH = 286;
export const MIN_INSPECTOR_WIDTH = 280;
export const MAX_INSPECTOR_WIDTH = 380;

const BORDER_COLOR_PRESETS = [
  '#FFFFFF',
  '#D1D5DB',
  '#18181B',
  '#3B82F6',
  '#F97316',
  '#10B981',
] as const;

const SECTION_TITLES: Record<InspectorSection, string> = {
  background: '背景',
  layout: '布局',
  frame: '样机',
  cursor: '光标',
  audio: '声音',
  zoom: '运镜',
};

const CURSOR_STYLE_LABELS: Record<CursorRenderStyle, string> = {
  system: '经典黑芯',
  white: '经典白芯',
  terracotta: '品牌陶土',
  gradient: '流光渐变',
  dot: '聚光圆环',
  pencil: '演示铅笔',
  hand: '经典手套',
  neon: '霓虹叠影',
  hidden: '隐藏',
};

const CURSOR_STYLE_OPTIONS: readonly CursorRenderStyle[] = [
  'system',
  'white',
  'terracotta',
  'gradient',
  'dot',
  'pencil',
  'hand',
  'neon',
  'hidden',
];

const CLICK_EFFECT_LABELS: Record<CursorClickEffect, string> = {
  press: '纯按压',
  ring: '单环波纹',
  doubleRing: '双环涟漪',
  halo: '柔和光晕',
  burst: '星芒火花',
  sparks: '微粒飞溅',
};

const CLICK_EFFECT_OPTIONS: readonly CursorClickEffect[] = [
  'press',
  'ring',
  'doubleRing',
  'halo',
  'burst',
  'sparks',
];

function CursorStyleGlyph({ style }: { style: CursorRenderStyle }) {
  switch (style) {
    case 'system':
      return (
        <svg viewBox="0 0 28 28" className="cursor-glyph" aria-hidden="true">
          <path d="M7 4 L7 23 L11.8 18.2 L15.2 25 L17.8 23.6 L14.4 17 L20.8 17 Z" fill="#18181B" stroke="#FFFFFF" strokeWidth="1.6" strokeLinejoin="round" />
        </svg>
      );
    case 'white':
      return (
        <svg viewBox="0 0 28 28" className="cursor-glyph" aria-hidden="true">
          <path d="M7 4 L7 23 L11.8 18.2 L15.2 25 L17.8 23.6 L14.4 17 L20.8 17 Z" fill="#FFFFFF" stroke="#18181B" strokeWidth="1.6" strokeLinejoin="round" />
        </svg>
      );
    case 'terracotta':
      return (
        <svg viewBox="0 0 28 28" className="cursor-glyph" aria-hidden="true">
          <path d="M7 5 L7 23 L12 18.2 L20 17.4 Z" fill="#DA7A52" stroke="#FFFFFF" strokeWidth="1.6" strokeLinejoin="round" />
        </svg>
      );
    case 'gradient':
      return (
        <svg viewBox="0 0 28 28" className="cursor-glyph" aria-hidden="true">
          <defs>
            <linearGradient id="cg-mini" x1="0" y1="0" x2="1" y2="1">
              <stop offset="0%" stopColor="#60A5FA" />
              <stop offset="50%" stopColor="#A78BFA" />
              <stop offset="100%" stopColor="#F472B6" />
            </linearGradient>
          </defs>
          <path d="M7 5 L21 16 L13.2 17.2 L9 23 Z" fill="url(#cg-mini)" stroke="#FFFFFF" strokeWidth="1.4" strokeLinejoin="round" />
        </svg>
      );
    case 'dot':
      return (
        <svg viewBox="0 0 28 28" className="cursor-glyph" aria-hidden="true">
          <circle cx="14" cy="14" r="7.5" fill="rgba(218, 122, 82, 0.85)" stroke="#FFFFFF" strokeWidth="2" />
        </svg>
      );
    case 'pencil':
      return (
        <svg viewBox="0 0 28 28" className="cursor-glyph" aria-hidden="true">
          <g transform="rotate(-45 14 14)">
            <rect x="10.5" y="6" width="7" height="12" rx="1.2" fill="#FBBF24" stroke="#18181B" strokeWidth="1.2" />
            <rect x="10.5" y="4.5" width="7" height="3" rx="1" fill="#F87171" stroke="#18181B" strokeWidth="1.2" />
            <polygon points="10.5,18 17.5,18 14,24" fill="#FDE68A" stroke="#18181B" strokeWidth="1.2" strokeLinejoin="round" />
          </g>
        </svg>
      );
    case 'hand':
      return (
        <svg viewBox="0 0 28 28" className="cursor-glyph" aria-hidden="true">
          <path d="M12 6 A1.6 1.6 0 0 1 15.2 6 V12 H17 A1.5 1.5 0 0 1 18.5 13.5 V14.5 H20 A1.5 1.5 0 0 1 21.5 16 V19.5 C21.5 22.5 19 24.5 16 24.5 H12.5 C10 24.5 8.5 23 7.8 21 L6 16.5 A1.6 1.6 0 0 1 8.8 15 L12 17.2 Z" fill="#FFFFFF" stroke="#18181B" strokeWidth="1.4" strokeLinejoin="round" />
        </svg>
      );
    case 'neon':
      return (
        <svg viewBox="0 0 28 28" className="cursor-glyph" aria-hidden="true">
          <path d="M9.5 6.5 L9.5 24 L14 19.5 L17 25.5 L19.5 24.2 L16.5 18.5 L22.5 18.5 Z" fill="#22D3EE" opacity="0.78" />
          <path d="M8.2 5.2 L8.2 22.7 L12.7 18.2 L15.7 24.2 L18.2 22.9 L15.2 17.2 L21.2 17.2 Z" fill="#EC4899" opacity="0.78" />
          <path d="M7 4 L7 21.5 L11.5 17 L14.5 23 L17 21.7 L14 16 L20 16 Z" fill="#FFFFFF" stroke="#18181B" strokeWidth="1.2" strokeLinejoin="round" />
        </svg>
      );
    case 'hidden':
      return (
        <svg viewBox="0 0 28 28" className="cursor-glyph" aria-hidden="true">
          <circle cx="14" cy="14" r="8" fill="none" stroke="currentColor" strokeWidth="1.8" opacity="0.7" />
          <line x1="8.5" y1="8.5" x2="19.5" y2="19.5" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" opacity="0.7" />
        </svg>
      );
  }
}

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
    const showBackground = p.appearance.showBackground !== false;
    const borderWidth = p.appearance.borderWidth ?? 0;
    const layoutSummaryParts = [
      ASPECT_RATIO_SHORT_LABELS[p.appearance.aspectRatio],
      showBackground ? `${p.appearance.padding}px` : '无边距',
      ...(borderWidth > 0 ? [`${Math.round(borderWidth)}px 边`] : []),
    ];
    const groups: readonly (readonly { section: InspectorSection; summary: string }[])[] = [
      [
        {
          section: 'background',
          summary: showBackground ? BACKGROUND_LABELS[p.appearance.backgroundId] : '无背景',
        },
        { section: 'layout', summary: layoutSummaryParts.join(' · ') },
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
      case 'background': {
        const showBackground = p.appearance.showBackground !== false;
        return (
          <div className="inspector-fields">
            <EditorToggle
              label="显示背景"
              checked={showBackground}
              onChange={(nextShow) =>
                onApplyStep((prev) => ({
                  ...prev,
                  appearance: { ...prev.appearance, showBackground: nextShow },
                }))
              }
            />
            <div className="inspector-swatch-grid" data-disabled={!showBackground}>
              {BACKGROUND_IDS.map((id) => {
                const stops = BACKGROUND_STOPS[id];
                return (
                  <button
                    key={id}
                    type="button"
                    className="inspector-swatch"
                    data-active={showBackground && p.appearance.backgroundId === id}
                    onClick={() =>
                      onApplyStep((prev) => ({
                        ...prev,
                        appearance: {
                          ...prev.appearance,
                          showBackground: true,
                          backgroundId: id,
                        },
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
          </div>
        );
      }

      case 'layout': {
        const showBackground = p.appearance.showBackground !== false;
        const borderWidth = p.appearance.borderWidth ?? 0;
        const borderColor = (p.appearance.borderColor ?? DEFAULT_BORDER_COLOR).toUpperCase();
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
                    {ASPECT_RATIO_SHORT_LABELS[ratio]}
                  </button>
                ))}
              </div>
            </div>

            <EditorSlider
              label="背景边距"
              value={showBackground ? p.appearance.padding : 0}
              min={0}
              max={110}
              step={1}
              unit="px"
              onDragStart={onBeginTransaction}
              onDragEnd={onCommitTransaction}
              onChange={(padding) =>
                onUpdateLive((prev) => ({
                  ...prev,
                  appearance: {
                    ...prev.appearance,
                    padding,
                    showBackground: padding > 0 ? true : prev.appearance.showBackground,
                    frameStyle: padding === 0 ? 'none' : prev.appearance.frameStyle,
                  },
                }))
              }
              onCommit={(padding) =>
                onApplyStep((prev) => ({
                  ...prev,
                  appearance: {
                    ...prev.appearance,
                    padding,
                    showBackground: padding > 0 ? true : prev.appearance.showBackground,
                    frameStyle: padding === 0 ? 'none' : prev.appearance.frameStyle,
                  },
                }))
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
              label="画面边框"
              value={borderWidth}
              min={0}
              max={MAX_BORDER_WIDTH}
              step={1}
              unit="px"
              onDragStart={onBeginTransaction}
              onDragEnd={onCommitTransaction}
              onChange={(nextBorderWidth) =>
                onUpdateLive((prev) => ({
                  ...prev,
                  appearance: { ...prev.appearance, borderWidth: nextBorderWidth },
                }))
              }
              onCommit={(nextBorderWidth) =>
                onApplyStep((prev) => ({
                  ...prev,
                  appearance: { ...prev.appearance, borderWidth: nextBorderWidth },
                }))
              }
              onPillUpdate={onPillUpdate}
            />

            <div className="inspector-color-row">
              <span className="inspector-field-title">边框颜色</span>
              <div className="inspector-color-controls">
                <div className="inspector-color-swatches">
                  {BORDER_COLOR_PRESETS.map((hex) => (
                    <button
                      key={hex}
                      type="button"
                      className="inspector-color-dot"
                      data-active={borderColor === hex}
                      style={{ backgroundColor: hex }}
                      aria-label={`选择边框颜色 ${hex}`}
                      title={hex}
                      onClick={() =>
                        onApplyStep((prev) => ({
                          ...prev,
                          appearance: {
                            ...prev.appearance,
                            borderColor: hex,
                            borderWidth: (prev.appearance.borderWidth ?? 0) > 0 ? prev.appearance.borderWidth : 4,
                          },
                        }))
                      }
                    />
                  ))}
                </div>
                <label className="inspector-color-picker" title="自定义边框颜色">
                  <input
                    type="color"
                    value={/^#[0-9A-F]{6}$/.test(borderColor) ? borderColor : DEFAULT_BORDER_COLOR}
                    aria-label="自定义边框颜色"
                    onChange={(e) => {
                      const nextColor = e.target.value.toUpperCase();
                      onApplyStep((prev) => ({
                        ...prev,
                        appearance: {
                          ...prev.appearance,
                          borderColor: nextColor,
                          borderWidth: (prev.appearance.borderWidth ?? 0) > 0 ? prev.appearance.borderWidth : 4,
                        },
                      }));
                    }}
                  />
                </label>
              </div>
            </div>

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
      }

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

      case 'cursor': {
        const activeClickEffect = p.cursor.clickEffect ?? 'ring';
        return (
          <div className="inspector-fields">
            <div className="inspector-field-group">
              <span className="inspector-field-title">光标样式</span>
              <div className="cursor-style-grid">
                {CURSOR_STYLE_OPTIONS.map((style) => (
                  <button
                    key={style}
                    type="button"
                    className="cursor-style-tile"
                    data-active={p.cursor.style === style}
                    onClick={() =>
                      onApplyStep((prev) => ({ ...prev, cursor: { ...prev.cursor, style } }))
                    }
                  >
                    <CursorStyleGlyph style={style} />
                    <span>{CURSOR_STYLE_LABELS[style]}</span>
                  </button>
                ))}
              </div>
            </div>

            <div className="inspector-field-group">
              <span className="inspector-field-title">点击动效</span>
              <div className="cursor-effect-grid">
                {CLICK_EFFECT_OPTIONS.map((effect) => (
                  <button
                    key={effect}
                    type="button"
                    className="cursor-effect-btn"
                    data-active={p.cursor.clickRipple && activeClickEffect === effect}
                    onClick={() =>
                      onApplyStep((prev) => ({
                        ...prev,
                        cursor: {
                          ...prev.cursor,
                          clickRipple: true,
                          clickEffect: effect,
                        },
                      }))
                    }
                  >
                    {CLICK_EFFECT_LABELS[effect]}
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
              label="点击反馈特效"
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
      }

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

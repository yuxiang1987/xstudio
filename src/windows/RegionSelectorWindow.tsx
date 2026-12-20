import { useCallback, useEffect, useRef, useState } from 'react';
import { emitTo, listen } from '@tauri-apps/api/event';
import type { AppEventMap, RecorderPhase, RegionSelectorMode } from '../core/types';
import { ipcClient } from '../store/ipcClient';

const MIN_PHYS_WIDTH = 160;
const MIN_PHYS_HEIGHT = 120;
const HANDLE_CAPTURE_RADIUS = 16;
const HANDLE_OUTER_RADIUS = 8; // 16px diameter
const HANDLE_INNER_RADIUS = 5; // 10px diameter
const VIEWFINDER_RADIUS = 16;

type HandleId = 'nw' | 'n' | 'ne' | 'e' | 'se' | 's' | 'sw' | 'w';

interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

interface MonitorBoundPayload {
  monitorId: string;
  dpiScale: number;
  passthrough: boolean;
  mode?: RegionSelectorMode;
  previewRect?: Rect;
  badgeLabel?: string;
}

interface DragState {
  mode: 'move' | 'draw' | HandleId;
  startX: number;
  startY: number;
  origin: Rect;
}

function getHandlePoints(r: Rect): Array<{ id: HandleId; x: number; y: number; cursor: string }> {
  const cx = r.x + r.width / 2;
  const cy = r.y + r.height / 2;
  const right = r.x + r.width;
  const bottom = r.y + r.height;
  return [
    { id: 'nw', x: r.x, y: r.y, cursor: 'nwse-resize' },
    { id: 'n', x: cx, y: r.y, cursor: 'ns-resize' },
    { id: 'ne', x: right, y: r.y, cursor: 'nesw-resize' },
    { id: 'e', x: right, y: cy, cursor: 'ew-resize' },
    { id: 'se', x: right, y: bottom, cursor: 'nwse-resize' },
    { id: 's', x: cx, y: bottom, cursor: 'ns-resize' },
    { id: 'sw', x: r.x, y: bottom, cursor: 'nesw-resize' },
    { id: 'w', x: r.x, y: cy, cursor: 'ew-resize' },
  ];
}

function hitTestHandle(px: number, py: number, r: Rect): { id: HandleId; cursor: string } | null {
  for (const h of getHandlePoints(r)) {
    const dx = px - h.x;
    const dy = py - h.y;
    if (dx * dx + dy * dy <= HANDLE_CAPTURE_RADIUS * HANDLE_CAPTURE_RADIUS) {
      return { id: h.id, cursor: h.cursor };
    }
  }
  return null;
}

function isInsideRect(px: number, py: number, r: Rect): boolean {
  return px >= r.x && px <= r.x + r.width && py >= r.y && py <= r.y + r.height;
}

function makeDefaultRect(vw: number, vh: number, minW: number, minH: number): Rect {
  const width = Math.min(vw, Math.max(minW, Math.round(vw * 0.6)));
  const height = Math.min(vh, Math.max(minH, Math.round(vh * 0.6)));
  return {
    x: Math.max(0, Math.round((vw - width) / 2)),
    y: Math.max(0, Math.round((vh - height) / 2)),
    width,
    height,
  };
}

function clampRect(r: Rect, vw: number, vh: number, minW: number, minH: number): Rect {
  const width = Math.min(vw, Math.max(minW, r.width));
  const height = Math.min(vh, Math.max(minH, r.height));
  const x = Math.min(Math.max(0, r.x), Math.max(0, vw - width));
  const y = Math.min(Math.max(0, r.y), Math.max(0, vh - height));
  return { x, y, width, height };
}

function drawRoundedRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  radius: number,
) {
  const r = Math.min(radius, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.arcTo(x + w, y, x + w, y + h, r);
  ctx.arcTo(x + w, y + h, x, y + h, r);
  ctx.arcTo(x, y + h, x, y, r);
  ctx.arcTo(x, y, x + w, y, r);
  ctx.closePath();
}

function drawCaptureViewfinder(
  ctx: CanvasRenderingContext2D,
  r: Rect,
  inset: number,
  color: string,
) {
  const minX = r.x + inset;
  const minY = r.y + inset;
  const maxX = r.x + r.width - inset;
  const maxY = r.y + r.height - inset;
  const w = maxX - minX;
  const h = maxY - minY;
  if (w < 8 || h < 8) return;

  const arm = Math.min(28, w / 3, h / 3);
  const rad = Math.min(VIEWFINDER_RADIUS, arm);

  ctx.save();
  ctx.strokeStyle = color;
  ctx.lineWidth = 3;
  ctx.lineCap = 'round';
  ctx.lineJoin = 'round';

  // Top-left
  ctx.beginPath();
  ctx.moveTo(minX, minY + arm);
  ctx.arcTo(minX, minY, minX + arm, minY, rad);
  ctx.lineTo(minX + arm, minY);
  ctx.stroke();

  // Top-right
  ctx.beginPath();
  ctx.moveTo(maxX - arm, minY);
  ctx.arcTo(maxX, minY, maxX, minY + arm, rad);
  ctx.lineTo(maxX, minY + arm);
  ctx.stroke();

  // Bottom-right
  ctx.beginPath();
  ctx.moveTo(maxX, maxY - arm);
  ctx.arcTo(maxX, maxY, maxX - arm, maxY, rad);
  ctx.lineTo(maxX - arm, maxY);
  ctx.stroke();

  // Bottom-left
  ctx.beginPath();
  ctx.moveTo(minX + arm, maxY);
  ctx.arcTo(minX, maxY, minX, maxY - arm, rad);
  ctx.lineTo(minX, maxY - arm);
  ctx.stroke();

  ctx.restore();
}

export function RegionSelectorWindow() {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [phase, setPhase] = useState<RecorderPhase>('idle');
  const [cursorStyle, setCursorStyle] = useState<string>('crosshair');

  const monitorIdRef = useRef<string>('');
  const dpiRef = useRef<number>(window.devicePixelRatio || 1);
  const modeRef = useRef<RegionSelectorMode>('region');
  const previewRectRef = useRef<Rect | null>(null);
  const badgeLabelRef = useRef<string | null>(null);
  const rectRef = useRef<Rect>(
    makeDefaultRect(
      window.innerWidth || 1280,
      window.innerHeight || 720,
      Math.ceil(MIN_PHYS_WIDTH / (window.devicePixelRatio || 1)),
      Math.ceil(MIN_PHYS_HEIGHT / (window.devicePixelRatio || 1)),
    ),
  );
  const dragRef = useRef<DragState | null>(null);
  const phaseRef = useRef<RecorderPhase>('idle');
  const emitRafRef = useRef<number | null>(null);

  const isLocked = phase === 'countdown' || phase === 'recording' || phase === 'paused';

  const getMinLogical = useCallback(() => {
    const dpr = dpiRef.current || 1;
    const vw = window.innerWidth || 1;
    const vh = window.innerHeight || 1;
    return {
      minW: Math.min(vw, Math.ceil(MIN_PHYS_WIDTH / dpr)),
      minH: Math.min(vh, Math.ceil(MIN_PHYS_HEIGHT / dpr)),
    };
  }, []);

  const emitSelectionNow = useCallback(() => {
    const monitorId = monitorIdRef.current;
    if (!monitorId) return;
    const r = rectRef.current;
    void emitTo('recorder-island', 'region-selector://selection-changed', {
      monitorId,
      x: Math.round(r.x),
      y: Math.round(r.y),
      width: Math.round(r.width),
      height: Math.round(r.height),
    }).catch(() => {});
  }, []);

  const scheduleEmitSelection = useCallback(() => {
    if (emitRafRef.current !== null) return;
    emitRafRef.current = window.requestAnimationFrame(() => {
      emitRafRef.current = null;
      emitSelectionNow();
    });
  }, [emitSelectionNow]);

  const draw = useCallback(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const vw = window.innerWidth || 1;
    const vh = window.innerHeight || 1;
    const dpr = window.devicePixelRatio || dpiRef.current || 1;

    const targetW = Math.max(1, Math.round(vw * dpr));
    const targetH = Math.max(1, Math.round(vh * dpr));
    if (canvas.width !== targetW || canvas.height !== targetH) {
      canvas.width = targetW;
      canvas.height = targetH;
    }

    ctx.save();
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, vw, vh);

    const isDark = document.documentElement.getAttribute('data-theme') === 'dark';
    const accent = isDark ? 'rgba(218, 122, 82, 0.96)' : 'rgba(196, 99, 63, 0.96)';
    const handleAccent = isDark ? 'rgba(218, 122, 82, 0.98)' : 'rgba(196, 99, 63, 0.98)';

    // 全屏显示器切换预览 / 单窗口悬停与选中高亮预览（强制鼠标穿透，不压暗桌面）
    if (modeRef.current !== 'region') {
      const raw = previewRectRef.current ?? { x: 0, y: 0, width: vw, height: vh };
      const px = Math.max(0, Math.min(vw, raw.x));
      const py = Math.max(0, Math.min(vh, raw.y));
      const pw = Math.max(0, Math.min(vw - px, raw.width));
      const ph = Math.max(0, Math.min(vh - py, raw.height));
      if (pw >= 16 && ph >= 16) {
        const target: Rect = { x: px, y: py, width: pw, height: ph };

        ctx.strokeStyle = accent;
        ctx.lineWidth = 3;
        ctx.strokeRect(
          target.x + 1.5,
          target.y + 1.5,
          Math.max(0, target.width - 3),
          Math.max(0, target.height - 3),
        );

        ctx.strokeStyle = 'rgba(255, 255, 255, 0.52)';
        ctx.lineWidth = 1;
        ctx.strokeRect(
          target.x + 3.5,
          target.y + 3.5,
          Math.max(0, target.width - 7),
          Math.max(0, target.height - 7),
        );

        drawCaptureViewfinder(ctx, target, 8, accent);

        const badge = badgeLabelRef.current?.trim();
        if (badge) {
          ctx.font = '600 12px "Segoe UI", "Microsoft YaHei UI", sans-serif';
          const maxBadgeW = Math.max(80, Math.min(360, target.width - 28));
          let displayText = badge;
          if (ctx.measureText(displayText).width > maxBadgeW - 20) {
            while (displayText.length > 4 && ctx.measureText(`${displayText}…`).width > maxBadgeW - 20) {
              displayText = displayText.slice(0, -1);
            }
            displayText = `${displayText}…`;
          }
          const badgeW = Math.ceil(ctx.measureText(displayText).width + 20);
          const badgeH = 26;
          const badgeX = Math.min(Math.max(12, target.x + 14), Math.max(12, vw - badgeW - 12));
          const badgeY = Math.min(Math.max(12, target.y + 14), Math.max(12, vh - badgeH - 12));

          drawRoundedRect(ctx, badgeX, badgeY, badgeW, badgeH, 7);
          ctx.fillStyle = accent;
          ctx.fill();

          ctx.fillStyle = '#FFFFFF';
          ctx.textAlign = 'left';
          ctx.textBaseline = 'middle';
          ctx.fillText(displayText, badgeX + 10, badgeY + badgeH / 2 + 0.5);
        }
      }
      ctx.restore();
      return;
    }

    const locked =
      phaseRef.current === 'countdown' ||
      phaseRef.current === 'recording' ||
      phaseRef.current === 'paused';
    const r = rectRef.current;

    // Full-screen dim mask with transparent cutout
    ctx.fillStyle = locked ? 'rgba(0, 0, 0, 0.42)' : 'rgba(0, 0, 0, 0.25)';
    ctx.fillRect(0, 0, vw, vh);
    ctx.clearRect(r.x, r.y, r.width, r.height);

    if (locked) {
      // Locked / recording guide frame: 3px terracotta solid + 1px white [7, 7] dashed overlay
      ctx.strokeStyle = accent;
      ctx.lineWidth = 3;
      ctx.strokeRect(r.x + 1.5, r.y + 1.5, Math.max(0, r.width - 3), Math.max(0, r.height - 3));

      ctx.save();
      ctx.strokeStyle = 'rgba(255, 255, 255, 0.82)';
      ctx.lineWidth = 1;
      ctx.setLineDash([7, 7]);
      ctx.strokeRect(r.x + 1.5, r.y + 1.5, Math.max(0, r.width - 3), Math.max(0, r.height - 3));
      ctx.restore();
    } else {
      // Ready state: 3px outer terracotta border inset 1.5px + 1px inner white highlight inset +2px
      ctx.strokeStyle = accent;
      ctx.lineWidth = 3;
      ctx.strokeRect(r.x + 1.5, r.y + 1.5, Math.max(0, r.width - 3), Math.max(0, r.height - 3));

      ctx.strokeStyle = 'rgba(255, 255, 255, 0.44)';
      ctx.lineWidth = 1;
      ctx.strokeRect(r.x + 3.5, r.y + 3.5, Math.max(0, r.width - 7), Math.max(0, r.height - 7));

      // CaptureViewfinder 4 rounded corner arcs (radius = 16px)
      drawCaptureViewfinder(ctx, r, 6, accent);

      // 8 circular resize handles (16px outer terracotta, 10px white core)
      for (const h of getHandlePoints(r)) {
        ctx.beginPath();
        ctx.arc(h.x, h.y, HANDLE_OUTER_RADIUS, 0, Math.PI * 2);
        ctx.fillStyle = handleAccent;
        ctx.fill();

        ctx.beginPath();
        ctx.arc(h.x, h.y, HANDLE_INNER_RADIUS, 0, Math.PI * 2);
        ctx.fillStyle = '#FFFFFF';
        ctx.fill();
      }

      // Center physical pixel size HUD pill (height 32px, padding-x 14px, radius 9px)
      const scaleForHud = window.devicePixelRatio || dpiRef.current || 1;
      const physW = Math.round(r.width * scaleForHud);
      const physH = Math.round(r.height * scaleForHud);
      const label = `${physW} × ${physH}`;

      ctx.font = '600 12.5px "Cascadia Mono", "Consolas", ui-monospace, monospace';
      const textW = ctx.measureText(label).width;
      const pillW = Math.ceil(textW + 28);
      const pillH = 32;
      const pillX = r.x + (r.width - pillW) / 2;
      const pillY = r.y + (r.height - pillH) / 2;

      if (r.width >= 80 && r.height >= 40) {
        drawRoundedRect(ctx, pillX, pillY, pillW, pillH, 9);
        ctx.fillStyle = 'rgba(0, 0, 0, 0.78)';
        ctx.fill();

        ctx.fillStyle = '#FFFFFF';
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillText(label, pillX + pillW / 2, pillY + pillH / 2 + 0.5);
      }
    }

    ctx.restore();
  }, []);

  useEffect(() => {
    phaseRef.current = phase;
    draw();
  }, [phase, draw]);

  useEffect(() => {
    const handleResize = () => {
      dpiRef.current = window.devicePixelRatio || dpiRef.current || 1;
      if (modeRef.current !== 'region') {
        draw();
        return;
      }
      const vw = window.innerWidth || 1;
      const vh = window.innerHeight || 1;
      const { minW, minH } = getMinLogical();
      rectRef.current = clampRect(rectRef.current, vw, vh, minW, minH);
      draw();
      emitSelectionNow();
    };
    window.addEventListener('resize', handleResize);
    draw();
    return () => {
      window.removeEventListener('resize', handleResize);
      if (emitRafRef.current !== null) {
        window.cancelAnimationFrame(emitRafRef.current);
      }
    };
  }, [draw, emitSelectionNow, getMinLogical]);

  // Listen for Esc to cancel selection while unlocked or cancel active countdown
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      if (phaseRef.current === 'countdown') {
        e.preventDefault();
        void ipcClient.cancelCountdown().catch(() => {});
        return;
      }
      if (phaseRef.current === 'idle') {
        void ipcClient.setRegionSelectorState({ visible: false, passthrough: false }).catch(() => {});
        void emitTo('recorder-island', 'region-selector://cancelled', {}).catch(() => {});
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  // Subscribe to monitor binding & recorder state changes
  useEffect(() => {
    let active = true;
    const unlisteners: Array<() => void> = [];

    const setup = async () => {
      const u1 = await listen<MonitorBoundPayload>('region-selector://monitor-bound', (event) => {
        if (!active) return;
        const { monitorId, dpiScale, mode, previewRect, badgeLabel } = event.payload;
        const prevMonitor = monitorIdRef.current;
        const prevMode = modeRef.current;
        monitorIdRef.current = monitorId;
        modeRef.current = mode ?? 'region';
        previewRectRef.current = previewRect ?? null;
        badgeLabelRef.current = badgeLabel ?? null;
        if (dpiScale > 0) {
          dpiRef.current = dpiScale;
        }
        // Wait one frame for window resize to settle after SetWindowPos
        window.requestAnimationFrame(() => {
          if (!active) return;
          if (modeRef.current !== 'region') {
            draw();
            return;
          }
          const vw = window.innerWidth || 1;
          const vh = window.innerHeight || 1;
          const { minW, minH } = getMinLogical();
          if (prevMonitor !== monitorId || prevMode !== 'region') {
            rectRef.current = makeDefaultRect(vw, vh, minW, minH);
          } else {
            rectRef.current = clampRect(rectRef.current, vw, vh, minW, minH);
          }
          draw();
          emitSelectionNow();
        });
      });
      if (!active) {
        u1();
        return;
      }
      unlisteners.push(u1);

      const u2 = await listen<AppEventMap['recorder://state-changed']>(
        'recorder://state-changed',
        (event) => {
          if (!active) return;
          setPhase(event.payload.phase);
        },
      );
      if (!active) {
        u2();
        return;
      }
      unlisteners.push(u2);
    };

    void setup();
    return () => {
      active = false;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, [draw, emitSelectionNow, getMinLogical]);

  const handlePointerDown = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (isLocked || modeRef.current !== 'region' || e.button !== 0) return;
    const canvas = canvasRef.current;
    if (!canvas) return;
    canvas.setPointerCapture(e.pointerId);

    const px = e.clientX;
    const py = e.clientY;
    const r = rectRef.current;

    const handle = hitTestHandle(px, py, r);
    if (handle) {
      dragRef.current = { mode: handle.id, startX: px, startY: py, origin: { ...r } };
      setCursorStyle(handle.cursor);
      return;
    }
    if (isInsideRect(px, py, r)) {
      dragRef.current = { mode: 'move', startX: px, startY: py, origin: { ...r } };
      setCursorStyle('grabbing');
      return;
    }
    dragRef.current = { mode: 'draw', startX: px, startY: py, origin: { x: px, y: py, width: 0, height: 0 } };
    setCursorStyle('crosshair');
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (isLocked || modeRef.current !== 'region') return;
    const px = e.clientX;
    const py = e.clientY;
    const drag = dragRef.current;
    const vw = window.innerWidth || 1;
    const vh = window.innerHeight || 1;
    const { minW, minH } = getMinLogical();

    if (!drag) {
      const r = rectRef.current;
      const handle = hitTestHandle(px, py, r);
      if (handle) {
        setCursorStyle(handle.cursor);
      } else if (isInsideRect(px, py, r)) {
        setCursorStyle('grab');
      } else {
        setCursorStyle('crosshair');
      }
      return;
    }

    const dx = px - drag.startX;
    const dy = py - drag.startY;
    const o = drag.origin;
    let next: Rect = { ...o };

    if (drag.mode === 'move') {
      next.x = Math.min(Math.max(0, o.x + dx), Math.max(0, vw - o.width));
      next.y = Math.min(Math.max(0, o.y + dy), Math.max(0, vh - o.height));
    } else if (drag.mode === 'draw') {
      const x1 = Math.min(Math.max(0, drag.startX), vw);
      const y1 = Math.min(Math.max(0, drag.startY), vh);
      const x2 = Math.min(Math.max(0, px), vw);
      const y2 = Math.min(Math.max(0, py), vh);
      next = clampRect(
        {
          x: Math.min(x1, x2),
          y: Math.min(y1, y2),
          width: Math.abs(x2 - x1),
          height: Math.abs(y2 - y1),
        },
        vw,
        vh,
        minW,
        minH,
      );
    } else {
      let left = o.x;
      let top = o.y;
      let right = o.x + o.width;
      let bottom = o.y + o.height;

      if (drag.mode.includes('w')) {
        left = Math.min(Math.max(0, o.x + dx), right - minW);
      }
      if (drag.mode.includes('e')) {
        right = Math.max(Math.min(vw, right + dx), left + minW);
      }
      if (drag.mode.includes('n')) {
        top = Math.min(Math.max(0, o.y + dy), bottom - minH);
      }
      if (drag.mode.includes('s')) {
        bottom = Math.max(Math.min(vh, bottom + dy), top + minH);
      }
      next = { x: left, y: top, width: right - left, height: bottom - top };
    }

    rectRef.current = next;
    draw();
    scheduleEmitSelection();
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!dragRef.current) return;
    dragRef.current = null;
    const canvas = canvasRef.current;
    if (canvas && canvas.hasPointerCapture(e.pointerId)) {
      canvas.releasePointerCapture(e.pointerId);
    }
    setCursorStyle('crosshair');
    emitSelectionNow();
  };

  return (
    <main className="region-selector-root" data-window="region-selector">
      <canvas
        ref={canvasRef}
        className="region-selector-canvas"
        style={{ cursor: isLocked ? 'default' : cursorStyle }}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerUp}
      />
    </main>
  );
}

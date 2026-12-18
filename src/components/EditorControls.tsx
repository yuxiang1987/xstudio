import { useEffect, useRef, useState } from 'react';
import type { CanvasPillState } from '../core/editorWorkbench';

export interface EditorSliderProps {
  label: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  unit?: string;
  displayScale?: number;
  decimals?: number;
  formatValue?: (value: number) => string;
  onChange: (next: number) => void;
  onCommit: (next: number) => void;
  onDragStart?: (value: number) => void;
  onDragEnd?: () => void;
  onPillUpdate?: (pill: CanvasPillState | null) => void;
}

export function EditorSlider({
  label,
  value,
  min,
  max,
  step = 1,
  unit = '',
  displayScale = 1,
  decimals = 0,
  formatValue,
  onChange,
  onCommit,
  onDragStart,
  onDragEnd,
  onPillUpdate,
}: EditorSliderProps) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState('');
  const [invalid, setInvalid] = useState(false);
  const [dragging, setDragging] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const draggingRef = useRef(false);

  const formatted = formatValue
    ? formatValue(value)
    : `${(value * displayScale).toFixed(decimals)}${unit ? ` ${unit}` : ''}`;

  const ratio = max > min ? Math.min(1, Math.max(0, (value - min) / (max - min))) : 0;

  useEffect(() => {
    if (editing && inputRef.current) {
      inputRef.current.focus();
      inputRef.current.select();
    }
  }, [editing]);

  const startEdit = () => {
    setDraft((value * displayScale).toFixed(decimals));
    setInvalid(false);
    setEditing(true);
  };

  const cancelEdit = () => {
    setEditing(false);
    setInvalid(false);
  };

  const submitEdit = (revertOnInvalid = false) => {
    const trimmed = draft.trim();
    const parsed = trimmed === '' ? Number.NaN : Number(trimmed);
    const minDisp = min * displayScale;
    const maxDisp = max * displayScale;
    if (!Number.isFinite(parsed) || parsed < minDisp - 1e-6 || parsed > maxDisp + 1e-6) {
      if (revertOnInvalid) {
        cancelEdit();
      } else {
        setInvalid(true);
      }
      return;
    }
    const raw = parsed / displayScale;
    const clamped = Math.min(max, Math.max(min, raw));
    const snapped = Math.round(clamped / step) * step;
    const finalVal = Number(snapped.toFixed(6));
    setEditing(false);
    setInvalid(false);
    if (Math.abs(finalVal - value) > 1e-6) {
      onCommit(finalVal);
    }
  };

  const handlePointerDown = () => {
    if (draggingRef.current) return;
    draggingRef.current = true;
    setDragging(true);
    onDragStart?.(value);
    onPillUpdate?.({ label, value: formatted });

    const finish = () => {
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish);
      if (!draggingRef.current) return;
      draggingRef.current = false;
      setDragging(false);
      onDragEnd?.();
      onPillUpdate?.(null);
    };
    window.addEventListener('pointerup', finish, { once: true });
    window.addEventListener('pointercancel', finish, { once: true });
  };

  return (
    <div className="ctrl-slider-block" data-dragging={dragging}>
      <div className="ctrl-slider-head">
        <span className="ctrl-slider-label">{label}</span>
        {editing ? (
          <input
            ref={inputRef}
            type="text"
            className="ctrl-readout-input font-mono"
            data-invalid={invalid}
            value={draft}
            aria-label={label}
            onChange={(e) => {
              setDraft(e.target.value);
              if (invalid) setInvalid(false);
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                submitEdit();
              } else if (e.key === 'Escape') {
                e.preventDefault();
                cancelEdit();
              }
            }}
            onBlur={() => submitEdit(true)}
          />
        ) : (
          <button
            type="button"
            className="ctrl-readout-pill font-mono"
            data-active={dragging}
            onClick={startEdit}
            title="点击输入精确数值"
          >
            {formatted}
          </button>
        )}
      </div>
      <div className="ctrl-slider-row">
        <div className="ctrl-slider-rail" aria-hidden="true">
          <div className="ctrl-slider-fill" style={{ width: `${ratio * 100}%` }} />
        </div>
        <input
          type="range"
          className="ctrl-slider-native"
          min={min}
          max={max}
          step={step}
          value={value}
          aria-label={label}
          onPointerDown={handlePointerDown}
          onChange={(e) => {
            const next = Number(e.target.value);
            if (draggingRef.current) {
              onChange(next);
              const nextFormatted = formatValue
                ? formatValue(next)
                : `${(next * displayScale).toFixed(decimals)}${unit ? ` ${unit}` : ''}`;
              onPillUpdate?.({ label, value: nextFormatted });
            } else {
              onCommit(next);
            }
          }}
        />
      </div>
    </div>
  );
}

export interface EditorToggleProps {
  label: string;
  checked: boolean;
  onChange: (next: boolean) => void;
}

export function EditorToggle({ label, checked, onChange }: EditorToggleProps) {
  return (
    <div className="ctrl-toggle-row">
      <span className="ctrl-slider-label">{label}</span>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        aria-label={label}
        className="ctrl-toggle"
        data-checked={checked}
        onClick={() => onChange(!checked)}
      >
        <span className="ctrl-toggle-thumb" />
      </button>
    </div>
  );
}

export interface CanvasParameterPillProps {
  pill: CanvasPillState | null;
  stageHeight: number;
}

export function CanvasParameterPill({ pill, stageHeight }: CanvasParameterPillProps) {
  const [rendered, setRendered] = useState<CanvasPillState | null>(pill);

  useEffect(() => {
    if (pill) {
      setRendered(pill);
      return;
    }
    const timer = window.setTimeout(() => {
      setRendered(null);
    }, 100);
    return () => window.clearTimeout(timer);
  }, [pill]);

  if (!rendered) {
    return null;
  }

  const placeBottom =
    rendered.objectY !== undefined && rendered.objectY < 0.25 && stageHeight > 120;

  return (
    <div
      className="canvas-param-pill"
      data-visible={pill !== null}
      data-position={placeBottom ? 'bottom' : 'top'}
      role="status"
      aria-live="polite"
    >
      <span className="canvas-param-pill-label">{rendered.label}</span>
      <span className="canvas-param-pill-value font-mono">{rendered.value}</span>
    </div>
  );
}

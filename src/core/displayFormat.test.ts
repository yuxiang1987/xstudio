// @ts-expect-error -- @types/bun is not installed in package.json.
import { describe, expect, test } from 'bun:test';
import { formatDisplayLabel, getDisplayPositionLabel } from './displayFormat';
import type { DisplayInfo } from './types';

function makeDisplay(
  monitorId: string,
  name: string,
  left: number,
  top: number,
  right: number,
  bottom: number,
  dpiScale: number,
  isPrimary: boolean,
): DisplayInfo {
  return {
    monitorId,
    name,
    rcMonitor: { left, top, right, bottom },
    dpiScale,
    isPrimary,
  };
}

describe('displayFormat', () => {
  test('formats primary and negative-origin secondary monitors with resolution and direction', () => {
    const primary = makeDisplay('DISPLAY1', '显示器 1', 0, 0, 2560, 1440, 1.5, true);
    const leftNeg = makeDisplay('DISPLAY2', '显示器 2', -1920, 0, 0, 1080, 1.0, false);
    const rightPos = makeDisplay('DISPLAY3', '显示器 3', 2560, 0, 4480, 1080, 1.25, false);
    const topNeg = makeDisplay('DISPLAY4', '显示器 4', 0, -1080, 1920, 0, 2.0, false);
    const bottomPos = makeDisplay('DISPLAY5', '显示器 5', 0, 1440, 1920, 2520, 1.0, false);
    const all = [primary, leftNeg, rightPos, topNeg, bottomPos];

    expect(formatDisplayLabel(primary, 0, all)).toBe('显示器 1 · 2560×1440（主屏）');
    expect(formatDisplayLabel(leftNeg, 1, all)).toBe('显示器 2 · 1920×1080（左侧）');
    expect(formatDisplayLabel(rightPos, 2, all)).toBe('显示器 3 · 1920×1080（右侧）');
    expect(formatDisplayLabel(topNeg, 3, all)).toBe('显示器 4 · 1920×1080（上方）');
    expect(formatDisplayLabel(bottomPos, 4, all)).toBe('显示器 5 · 1920×1080（下方）');
  });

  test('falls back to index name when display name is blank', () => {
    const primary = makeDisplay('DISPLAY1', '  ', 0, 0, 1920, 1080, 1.0, true);
    expect(getDisplayPositionLabel(primary, [primary])).toBe('主屏');
    expect(formatDisplayLabel(primary, 0, [primary])).toBe('显示器 1 · 1920×1080（主屏）');
  });
});

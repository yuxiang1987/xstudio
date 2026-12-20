// @ts-expect-error -- @types/bun is not installed in package.json.
import { describe, expect, test } from 'bun:test';
import {
  ASPECT_RATIO_TRANSITION_MS,
  easeInOutCubic,
  getPreviewCanvasDimensions,
  interpolateCanvasDimensions,
  resolveExportDimensions,
} from './canvasLayout';

describe('canvasLayout', () => {
  test('returns target logical preview dimensions for all 4 aspect ratio presets', () => {
    expect(ASPECT_RATIO_TRANSITION_MS).toBe(220);
    expect(getPreviewCanvasDimensions('16:9')).toEqual({ width: 1280, height: 720 });
    expect(getPreviewCanvasDimensions('9:16')).toEqual({ width: 640, height: 1138 });
    expect(getPreviewCanvasDimensions('1:1')).toEqual({ width: 800, height: 800 });
    expect(getPreviewCanvasDimensions('4:3')).toEqual({ width: 1024, height: 768 });
  });

  test('interpolates canvas dimensions with cubic easing over 220ms', () => {
    expect(easeInOutCubic(0)).toBe(0);
    expect(easeInOutCubic(0.5)).toBe(0.5);
    expect(easeInOutCubic(1)).toBe(1);
    expect(easeInOutCubic(0.25)).toBeCloseTo(0.0625, 10);
    expect(easeInOutCubic(0.75)).toBeCloseTo(0.9375, 10);

    const from = getPreviewCanvasDimensions('16:9');
    const to = getPreviewCanvasDimensions('9:16');

    expect(interpolateCanvasDimensions(from, to, -10)).toEqual(from);
    expect(interpolateCanvasDimensions(from, to, 0)).toEqual(from);
    expect(interpolateCanvasDimensions(from, to, 110)).toEqual({ width: 960, height: 929 });
    expect(interpolateCanvasDimensions(from, to, 220)).toEqual(to);
    expect(interpolateCanvasDimensions(from, to, 350)).toEqual(to);

    // Quarter-way uses cubic easing (4 * 0.25^3 = 0.0625), slower than linear midpoint.
    const quarter = interpolateCanvasDimensions(from, to, 55);
    expect(quarter.width).toBe(Math.round(1280 + (640 - 1280) * 0.0625));
    expect(quarter.height).toBe(Math.round(720 + (1138 - 720) * 0.0625));

    // Zero duration jumps directly to target.
    expect(interpolateCanvasDimensions(from, to, 0, 0)).toEqual(to);
  });

  test('computes even-aligned auto aspect ratio dimensions matching source video ratio', () => {
    // 16:10 laptop capture (2560x1600)
    expect(getPreviewCanvasDimensions('auto', { width: 2560, height: 1600 })).toEqual({
      width: 1152,
      height: 720,
    });
    expect(resolveExportDimensions('1080p', 'auto', { width: 2560, height: 1600 })).toEqual({
      width: 1728,
      height: 1080,
    });
    expect(resolveExportDimensions('2k', 'auto', { width: 2560, height: 1600 })).toEqual({
      width: 2304,
      height: 1440,
    });

    // Odd custom region capture (e.g. 1333x777) must still produce even dimensions.
    const customExport = resolveExportDimensions('1080p', 'auto', { width: 1333, height: 777 });
    expect(customExport.width % 2).toBe(0);
    expect(customExport.height % 2).toBe(0);
    expect(customExport.width).toBeLessThanOrEqual(1920);
    expect(customExport.height).toBeLessThanOrEqual(1080);

    // Standard 16:9 export stays exact 1920x1080.
    expect(resolveExportDimensions('1080p', 'auto', { width: 1920, height: 1080 })).toEqual({
      width: 1920,
      height: 1080,
    });
  });
});

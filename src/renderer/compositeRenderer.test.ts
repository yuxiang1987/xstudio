// @ts-expect-error -- @types/bun is not installed in package.json.
import { describe, expect, test } from 'bun:test';
import { computeCardHomographyInverse, type Mat3 } from '../core/zoomInterpolator';
import {
  BACKGROUND_STOPS,
  MIN_VISIBLE_CARD_EDGE_RATIO,
  REFERENCE_PADDING_WIDTH,
  type CompositeScene,
  type Render2DContext,
  computeContainedRect,
  fitCardRect,
  renderCompositeFrame,
  setCardLayerFactoryForTests,
} from './compositeRenderer';
import {
  type PerspectiveWarpRenderer,
  setPerspectiveRendererForTests,
} from './perspectiveRenderer';

describe('compositeRenderer pure helpers', () => {
  test('matches all 8 background gradient presets from prototype/index.html:951-960', () => {
    expect(Object.keys(BACKGROUND_STOPS).sort()).toEqual([
      'cobalt',
      'forest',
      'mint',
      'ocean',
      'slate',
      'sunset',
      'violet',
      'warmpaper',
    ]);
    expect(BACKGROUND_STOPS.ocean).toEqual(['#0F2027', '#203A43', '#2C5364']);
    expect(BACKGROUND_STOPS.cobalt).toEqual(['#0B1F4D', '#18479E', '#3A7BD5']);
    expect(BACKGROUND_STOPS.sunset).toEqual(['#2B1B2E', '#8E3A3E', '#DA7A52']);
    expect(BACKGROUND_STOPS.forest).toEqual(['#132A24', '#264E46', '#4A7C6F']);
    expect(BACKGROUND_STOPS.warmpaper).toEqual(['#EAE8E1', '#F5F4EF', '#E2DFD6']);
    expect(BACKGROUND_STOPS.slate).toEqual(['#1C1C1E', '#2C2C2E', '#3A3A3C']);
    expect(BACKGROUND_STOPS.violet).toEqual(['#1A1334', '#3D2B78', '#6B4C9A']);
    expect(BACKGROUND_STOPS.mint).toEqual(['#D9E4DC', '#EDF2EE', '#C7D8CD']);
  });

  test('enforces 20% minimum visible card edge by clamping padding while preserving aspect ratio', () => {
    expect(MIN_VISIBLE_CARD_EDGE_RATIO).toBe(0.2);
    expect(REFERENCE_PADDING_WIDTH).toBe(1280);

    // 16:9 canvas with excessive requested padding.
    const clamped = fitCardRect(1280, 720, 1920, 1080, 340);
    expect(Math.min(clamped.width, clamped.height)).toBeGreaterThanOrEqual(720 * 0.2 - 1e-4);
    expect(clamped.width / clamped.height).toBeCloseTo(16 / 9, 4);
    expect(clamped.x).toBeCloseTo((1280 - clamped.width) * 0.5, 6);
    expect(clamped.y).toBeCloseTo((720 - clamped.height) * 0.5, 6);

    // 9:16 portrait canvas hosting 16:9 source with excessive padding.
    const portrait = fitCardRect(640, 1138, 1920, 1080, 290);
    expect(Math.min(portrait.width, portrait.height)).toBeGreaterThanOrEqual(640 * 0.2 - 1e-4);
    expect(portrait.width / portrait.height).toBeCloseTo(16 / 9, 4);

    // Extreme 10:1 slender custom region must NOT be stretched when canvas cannot fit minEdge at 10:1.
    const slender = fitCardRect(1280, 720, 1000, 100, 50);
    expect(slender.width).toBeCloseTo(1280, 6);
    expect(slender.height).toBeCloseTo(128, 6);
    expect(slender.width / slender.height).toBeCloseTo(10, 6);
  });

  test('keeps source content strictly aspect-locked when reserving mockup header height', () => {
    const headerH = 30;
    const card = fitCardRect(1280, 720, 1920, 1080, 54, headerH);
    const contentH = card.height - headerH;
    expect(card.width / contentH).toBeCloseTo(16 / 9, 4);

    const videoRect = computeContainedRect(card.x, card.y + headerH, card.width, contentH, 1920, 1080);
    expect(videoRect.width / videoRect.height).toBeCloseTo(16 / 9, 4);
    expect(videoRect.width).toBeCloseTo(card.width, 4);
  });

  test('executes tilt3D between translate and scale, draws win11 without fillText, styles dot, skips out-of-bounds, and maps other cursor to arrow', () => {
    const calls: string[] = [];
    const filledPaths: unknown[] = [];
    const filledStyles: string[] = [];

    const mockCtx = {
      fillStyle: '',
      strokeStyle: '',
      lineWidth: 1,
      lineCap: 'butt',
      lineJoin: 'miter',
      globalAlpha: 1,
      shadowColor: '',
      shadowBlur: 0,
      shadowOffsetX: 0,
      shadowOffsetY: 0,
      imageSmoothingEnabled: true,
      imageSmoothingQuality: 'low',
      save: () => {},
      restore: () => {},
      beginPath: () => {},
      closePath: () => {},
      moveTo: () => {},
      lineTo: () => {},
      arcTo: () => {},
      arc: () => {},
      clip: () => {},
      fillRect: () => {},
      strokeRect: () => {
        calls.push('strokeRect');
      },
      fillText: () => {
        calls.push('fillText');
      },
      drawImage: () => {},
      createLinearGradient: () => ({ addColorStop: () => {} }),
      translate: (x: number, y: number) => {
        calls.push(`translate(${x},${y})`);
      },
      transform: () => {
        calls.push('transform');
      },
      scale: (x: number, y: number) => {
        calls.push(`scale(${x},${y})`);
      },
      rotate: () => {},
      fill: (path?: unknown) => {
        if (path !== undefined) {
          filledPaths.push(path);
        } else {
          filledStyles.push(String(mockCtx.fillStyle));
        }
      },
      stroke: () => {},
    } as unknown as Render2DContext;

    const baseScene: CompositeScene = {
      width: 1280,
      height: 720,
      sourceWidth: 1920,
      sourceHeight: 1080,
      appearance: {
        backgroundId: 'cobalt',
        aspectRatio: '16:9',
        padding: 54,
        cornerRadius: 16,
        shadowIntensity: 0,
        frameStyle: 'win11',
        tilt3D: true,
      },
      zoom: { scale: 1.5, focus: { x: 0.5, y: 0.5 } },
      outputTimeSec: 1.25,
      cursor: {
        position: { x: 0.5, y: 0.5 },
        opacity: 1,
        rotationRadians: 0,
        pressScale: 1,
        clickPhase: null,
        style: 'system',
        scale: 1,
        cursorKind: 'arrow',
      },
    };

    const originalPath2D = globalThis.Path2D;
    class StubPath2D {
      constructor(public readonly d: string) {}
    }
    (globalThis as unknown as { Path2D: unknown }).Path2D = StubPath2D;

    try {
      // 1. tilt3D runs strictly between center translate and zoom scale; win11 uses vector paths (no fillText).
      renderCompositeFrame(mockCtx, null, baseScene);
      const translateIdx = calls.indexOf('translate(640,360)');
      const transformIdx = calls.indexOf('transform');
      const scaleIdx = calls.indexOf('scale(1.5,1.5)');
      expect(translateIdx).toBeGreaterThanOrEqual(0);
      expect(transformIdx).toBeGreaterThan(translateIdx);
      expect(scaleIdx).toBeGreaterThan(transformIdx);
      expect(calls).not.toContain('fillText');
      expect(calls).toContain('strokeRect');

      const arrowPath = filledPaths[0] as StubPath2D;
      expect(arrowPath).toBeInstanceOf(StubPath2D);

      // 2. 'other' falls back to 'arrow' Path2D instance.
      filledPaths.length = 0;
      renderCompositeFrame(mockCtx, null, {
        ...baseScene,
        cursor: { ...baseScene.cursor!, cursorKind: 'other' },
      });
      expect(filledPaths[0]).toBe(arrowPath);

      // 3. 'dot' renders translucent accent fill.
      filledStyles.length = 0;
      renderCompositeFrame(mockCtx, null, {
        ...baseScene,
        cursor: { ...baseScene.cursor!, style: 'dot' },
      });
      expect(filledStyles).toContain('rgba(218, 122, 82, 0.88)');

      // 4. Out-of-bounds cursor is skipped.
      filledPaths.length = 0;
      renderCompositeFrame(mockCtx, null, {
        ...baseScene,
        cursor: { ...baseScene.cursor!, position: { x: 1.2, y: 0.5 } },
      });
      expect(filledPaths.length).toBe(0);
    } finally {
      (globalThis as unknown as { Path2D: unknown }).Path2D = originalPath2D;
    }
  });

  test('supports disabling background layer and drawing clipped inner border with custom color and width', () => {
    let gradientCount = 0;
    const fillRects: Array<{ style: string; x: number; y: number; w: number; h: number }> = [];
    const strokes: Array<{ style: string; width: number }> = [];

    const mockCtx = {
      fillStyle: '',
      strokeStyle: '',
      lineWidth: 1,
      imageSmoothingEnabled: true,
      imageSmoothingQuality: 'high',
      save: () => {},
      restore: () => {},
      beginPath: () => {},
      closePath: () => {},
      moveTo: () => {},
      lineTo: () => {},
      arcTo: () => {},
      arc: () => {},
      clip: () => {},
      translate: () => {},
      transform: () => {},
      scale: () => {},
      rotate: () => {},
      createLinearGradient: () => {
        gradientCount += 1;
        return { addColorStop: () => {} };
      },
      fillRect: (x: number, y: number, w: number, h: number) => {
        fillRects.push({ style: String(mockCtx.fillStyle), x, y, w, h });
      },
      stroke: () => {
        strokes.push({ style: String(mockCtx.strokeStyle), width: mockCtx.lineWidth });
      },
      fill: () => {},
    } as unknown as Render2DContext;

    renderCompositeFrame(mockCtx, null, {
      width: 1280,
      height: 720,
      sourceWidth: 1920,
      sourceHeight: 1080,
      appearance: {
        backgroundId: 'cobalt',
        showBackground: false,
        aspectRatio: '16:9',
        padding: 80,
        cornerRadius: 12,
        shadowIntensity: 50,
        borderWidth: 6,
        borderColor: '#3B82F6',
        frameStyle: 'none',
        tilt3D: false,
      },
      zoom: { scale: 1, focus: { x: 0.5, y: 0.5 } },
      cursor: null,
    });

    expect(gradientCount).toBe(0);
    // Layer 1 solid black base covers full canvas, Layer 5 video fill covers full 1280x720 (effective padding = 0).
    expect(fillRects[0]).toEqual({ style: '#000000', x: 0, y: 0, w: 1280, h: 720 });
    expect(fillRects[1]).toEqual({ style: '#0b0f17', x: 0, y: 0, w: 1280, h: 720 });
    // Inner border strokes with 2x width inside clip so visible inner thickness equals 6px at 720p reference scale.
    expect(strokes).toContainEqual({ style: '#3B82F6', width: 12 });
  });

  test('routes 2D scenes (with offsetX/offsetY) directly to Canvas2D without touching perspectiveRenderer', () => {
    const translates: Array<[number, number]> = [];
    let warpCallCount = 0;

    const mockCtx = {
      fillStyle: '',
      strokeStyle: '',
      lineWidth: 1,
      imageSmoothingEnabled: true,
      imageSmoothingQuality: 'high',
      save: () => {},
      restore: () => {},
      beginPath: () => {},
      closePath: () => {},
      moveTo: () => {},
      lineTo: () => {},
      arcTo: () => {},
      arc: () => {},
      clip: () => {},
      clearRect: () => {},
      fillRect: () => {},
      strokeRect: () => {},
      drawImage: () => {},
      createLinearGradient: () => ({ addColorStop: () => {} }),
      translate: (x: number, y: number) => {
        translates.push([x, y]);
      },
      transform: () => {},
      scale: () => {},
      rotate: () => {},
      fill: () => {},
      stroke: () => {},
    } as unknown as Render2DContext;

    const stubPerspective = {
      isAvailable: () => true,
      warp: () => {
        warpCallCount += 1;
        return null;
      },
    } as unknown as PerspectiveWarpRenderer;

    setPerspectiveRendererForTests(stubPerspective);
    try {
      renderCompositeFrame(mockCtx, null, {
        width: 1280,
        height: 720,
        sourceWidth: 1920,
        sourceHeight: 1080,
        appearance: {
          backgroundId: 'ocean',
          aspectRatio: '16:9',
          padding: 54,
          cornerRadius: 16,
          shadowIntensity: 0,
          frameStyle: 'none',
          tilt3D: false,
        },
        zoom: {
          scale: 1.5,
          focus: { x: 0.5, y: 0.5 },
          motionType: '2d',
          rotateX: 0,
          rotateY: 0,
          rotateZ: 0,
          offsetX: 0.1,
          offsetY: -0.05,
        },
        cursor: null,
      });

      expect(warpCallCount).toBe(0);
      // 1280 * 0.5 + 0.1 * 1280 = 768, 720 * 0.5 - 0.05 * 720 = 324
      expect(translates[0]).toEqual([768, 324]);
    } finally {
      setPerspectiveRendererForTests(null);
    }
  });

  test('routes 3D perspective scenes through reusable card layer + computeCardHomographyInverse + perspectiveRenderer', () => {
    const mainEvents: string[] = [];
    const mainDrawImages: Array<{ img: unknown; x: number; y: number }> = [];
    const cardEvents: string[] = [];
    const capturedWarps: Array<{ width: number; height: number; invH: Mat3 }> = [];
    let cardLayerCreateCount = 0;

    const makeMock2D = (events: string[], drawImages?: Array<{ img: unknown; x: number; y: number }>) =>
      ({
        fillStyle: '',
        strokeStyle: '',
        lineWidth: 1,
        imageSmoothingEnabled: true,
        imageSmoothingQuality: 'high',
        save: () => {},
        restore: () => {},
        beginPath: () => {},
        closePath: () => {},
        moveTo: () => {},
        lineTo: () => {},
        arcTo: () => {},
        arc: () => {},
        clip: () => {
          events.push('clip');
        },
        clearRect: () => {
          events.push('clearRect');
        },
        fillRect: () => {
          events.push('fillRect');
        },
        strokeRect: () => {},
        drawImage: (img: unknown, x: number, y: number) => {
          events.push('drawImage');
          drawImages?.push({ img, x, y });
        },
        createLinearGradient: () => {
          events.push('gradient');
          return { addColorStop: () => {} };
        },
        translate: () => {
          events.push('translate');
        },
        transform: () => {},
        scale: () => {},
        rotate: () => {},
        fill: () => {},
        stroke: () => {},
      }) as unknown as Render2DContext;

    const mainCtx = makeMock2D(mainEvents, mainDrawImages);
    const cardCtx = makeMock2D(cardEvents);
    const fakeCardCanvas = { width: 1280, height: 720 } as unknown as HTMLCanvasElement;
    const fakeWarpedCanvas = { width: 1280, height: 720 } as unknown as HTMLCanvasElement;

    setCardLayerFactoryForTests(() => {
      cardLayerCreateCount += 1;
      return { canvas: fakeCardCanvas, ctx: cardCtx };
    });
    setPerspectiveRendererForTests({
      isAvailable: () => true,
      warp: (_src: TexImageSource, width: number, height: number, invH: Mat3) => {
        capturedWarps.push({ width, height, invH });
        return fakeWarpedCanvas;
      },
    } as unknown as PerspectiveWarpRenderer);

    const scene: CompositeScene = {
      width: 1280,
      height: 720,
      sourceWidth: 1920,
      sourceHeight: 1080,
      appearance: {
        backgroundId: 'violet',
        aspectRatio: '16:9',
        padding: 54,
        cornerRadius: 16,
        shadowIntensity: 0,
        frameStyle: 'none',
        tilt3D: false,
      },
      zoom: {
        scale: 1.8,
        focus: { x: 0.25, y: 0.3 },
        motionType: '3d',
        rotateX: -8,
        rotateY: 14,
        rotateZ: -1.2,
        offsetX: 0.08,
        offsetY: -0.04,
      },
      cursor: null,
    };

    try {
      renderCompositeFrame(mainCtx, null, scene);
      renderCompositeFrame(mainCtx, null, scene);

      // Reuses single offscreen card layer canvas across frames.
      expect(cardLayerCreateCount).toBe(1);
      expect(capturedWarps.length).toBe(2);

      // Background drawn on mainCtx, card layers drawn on offscreen cardCtx, warped result composited onto mainCtx.
      expect(mainEvents).toContain('gradient');
      expect(mainEvents).not.toContain('clip');
      expect(cardEvents).toContain('clearRect');
      expect(cardEvents).toContain('clip');
      expect(mainDrawImages[0]).toEqual({ img: fakeWarpedCanvas, x: 0, y: 0 });

      // Verify exact match with computeCardHomographyInverse using the same anchorX/anchorY clamping.
      const card = fitCardRect(1280, 720, 1920, 1080, 54, 0);
      const focusX = card.x + 0.25 * card.width;
      const focusY = card.y + 0.3 * card.height;
      const halfW = 1280 / (2 * 1.8);
      const halfH = 720 / (2 * 1.8);
      const anchorX = Math.min(Math.max(focusX, halfW), 1280 - halfW);
      const anchorY = Math.min(Math.max(focusY, halfH), 720 - halfH);
      const expectedInvH = computeCardHomographyInverse({
        width: 1280,
        height: 720,
        scale: 1.8,
        anchorX,
        anchorY,
        rotateX: -8,
        rotateY: 14,
        rotateZ: -1.2,
        offsetX: 0.08,
        offsetY: -0.04,
      });

      expect(capturedWarps[0].width).toBe(1280);
      expect(capturedWarps[0].height).toBe(720);
      expect(capturedWarps[0].invH).toEqual(expectedInvH);
    } finally {
      setPerspectiveRendererForTests(null);
      setCardLayerFactoryForTests(null);
    }
  });

  test('falls back safely to 2D affine transform when WebGL2 is unavailable for a 3D scene', () => {
    const translates: Array<[number, number]> = [];
    const rotations: number[] = [];
    const scales: Array<[number, number]> = [];
    let clipCount = 0;

    const mockCtx = {
      fillStyle: '',
      strokeStyle: '',
      lineWidth: 1,
      imageSmoothingEnabled: true,
      imageSmoothingQuality: 'high',
      save: () => {},
      restore: () => {},
      beginPath: () => {},
      closePath: () => {},
      moveTo: () => {},
      lineTo: () => {},
      arcTo: () => {},
      arc: () => {},
      clip: () => {
        clipCount += 1;
      },
      fillRect: () => {},
      strokeRect: () => {},
      drawImage: () => {},
      createLinearGradient: () => ({ addColorStop: () => {} }),
      translate: (x: number, y: number) => {
        translates.push([x, y]);
      },
      transform: () => {},
      scale: (x: number, y: number) => {
        scales.push([x, y]);
      },
      rotate: (rad: number) => {
        rotations.push(rad);
      },
      fill: () => {},
      stroke: () => {},
    } as unknown as Render2DContext;

    // Default headless Bun environment has no WebGL2; must not throw and must render via 2D affine fallback.
    setPerspectiveRendererForTests(null);
    setCardLayerFactoryForTests(null);

    renderCompositeFrame(mockCtx, null, {
      width: 1280,
      height: 720,
      sourceWidth: 1920,
      sourceHeight: 1080,
      appearance: {
        backgroundId: 'cobalt',
        aspectRatio: '16:9',
        padding: 54,
        cornerRadius: 16,
        shadowIntensity: 0,
        frameStyle: 'none',
        tilt3D: false,
      },
      zoom: {
        scale: 1.6,
        focus: { x: 0.5, y: 0.5 },
        motionType: '3d',
        rotateX: 12,
        rotateY: -10,
        rotateZ: 5,
        offsetX: 0.05,
        offsetY: 0,
      },
      cursor: null,
    });

    expect(clipCount).toBe(1);
    expect(translates[0]).toEqual([704, 360]);
    expect(rotations.length).toBe(1);
    expect(rotations[0]).toBeCloseTo((5 * Math.PI) / 180, 6);
    expect(scales).toContainEqual([1.6, 1.6]);
  });
});

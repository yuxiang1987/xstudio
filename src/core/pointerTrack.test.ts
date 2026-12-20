// @ts-expect-error -- @types/bun is not installed in package.json (read-only in P1-T3).
import { describe, expect, test } from 'bun:test';
import {
  CLICK_RIPPLE_DURATION,
  CUT_BRIDGE_HALF_WINDOW,
  IDLE_FADE_IN_SEC,
  IDLE_FADE_OUT_SEC,
  IDLE_HIDE_DELAY_SEC,
  IDLE_MOVE_DEADZONE,
  MAX_CURSOR_TILT_RADIANS,
  MAXIMUM_CONTINUOUS_INPUT_GAP,
  MAXIMUM_SLOW_MOVE_DISTANCE,
  MAXIMUM_SLOW_MOVE_GAP,
  PointerTrackEngine,
  deriveSpringParams,
  quantizeSmoothness,
  quinticSmootherStep,
} from './pointerTrack';
import { TimelineMap } from './timelineOps';
import type { PointerEventRecord, PointerTrackFile } from './types';

function makeTrack(events: PointerEventRecord[]): PointerTrackFile {
  return {
    schemaVersion: 1,
    captureWidth: 1920,
    captureHeight: 1080,
    stopTrigger: 'hotkey',
    events,
  };
}

describe('pointerTrack', () => {
  test('locks idle pointer to lower.location when gap exceeds 120ms and exempts slow micro-moves', () => {
    const engine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.1, y: 0.1 }, inBounds: true, kind: 'move' },
        // Gap 0.40s > 0.12s and distance ~0.707 > 0.03 -> locked to (0.1, 0.1)
        { time: 0.4, location: { x: 0.6, y: 0.6 }, inBounds: true, kind: 'move' },
        // Gap 0.30s <= 0.50s and distance 0.02 <= 0.03 -> interpolated
        { time: 0.7, location: { x: 0.62, y: 0.6 }, inBounds: true, kind: 'move' },
      ]),
    );

    expect(MAXIMUM_CONTINUOUS_INPUT_GAP).toBe(0.12);
    expect(MAXIMUM_SLOW_MOVE_GAP).toBe(0.5);
    expect(MAXIMUM_SLOW_MOVE_DISTANCE).toBe(0.03);

    const idleMid = engine.sampleRaw(0.2);
    expect(idleMid.position).toEqual({ x: 0.1, y: 0.1 });

    const slowMid = engine.sampleRaw(0.55);
    expect(slowMid.position.x).toBeCloseTo(0.61, 10);
    expect(slowMid.position.y).toBeCloseTo(0.6, 10);
  });

  test('achieves strictly 0.0 click position residual for leftClick and rightClick off 240Hz grid', () => {
    const click1 = { time: 0.5137, location: { x: 0.812345, y: 0.234567 }, inBounds: true, kind: 'leftClick' as const };
    const click2 = { time: 0.6213, location: { x: 0.198765, y: 0.765432 }, inBounds: true, kind: 'rightClick' as const };

    const engine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.1, y: 0.1 }, inBounds: true, kind: 'move' },
        { time: 0.4, location: { x: 0.2, y: 0.2 }, inBounds: true, kind: 'move' },
        click1,
        { time: 0.55, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'leftUp' },
        click2,
        { time: 1.0, location: { x: 0.9, y: 0.9 }, inBounds: true, kind: 'move' },
      ]),
    );

    const eval1 = engine.evaluate(click1.time, {
      smoothness: 1.0,
      style: 'system',
      clickRipple: true,
      autoHideIdle: false,
    });
    expect(eval1.position.x).toBe(click1.location.x);
    expect(eval1.position.y).toBe(click1.location.y);
    expect(Math.abs(eval1.position.x - click1.location.x)).toBe(0);
    expect(Math.abs(eval1.position.y - click1.location.y)).toBe(0);
    expect(eval1.isPressed).toBe(true);
    expect(eval1.pressScale).toBeLessThanOrEqual(1);
    expect(eval1.pressScale).toBeGreaterThanOrEqual(0.86);
    expect(eval1.clickPhase).toBe(0);

    const eval2 = engine.evaluate(click2.time, {
      smoothness: 1.0,
      style: 'system',
      clickRipple: true,
      autoHideIdle: false,
    });
    expect(eval2.position.x).toBe(click2.location.x);
    expect(eval2.position.y).toBe(click2.location.y);
    expect(Math.abs(eval2.position.x - click2.location.x)).toBe(0);
    expect(Math.abs(eval2.position.y - click2.location.y)).toBe(0);
  });

  test('quantizes smoothness in 0.05 steps, derives spring params, and hits 2-slot LRU cache', () => {
    expect(quantizeSmoothness(0.32)).toBe(0.3);
    expect(quantizeSmoothness(0.33)).toBe(0.35);
    expect(quantizeSmoothness(-0.5)).toBe(0);
    expect(quantizeSmoothness(1.8)).toBe(1);

    const params = deriveSpringParams(0.5);
    expect(params.quantized).toBe(0.5);
    expect(params.mass).toBe(1.0);
    expect(params.stiffness).toBeCloseTo(680, 10);
    expect(params.damping).toBeCloseTo(2 * Math.sqrt(680) * 0.98, 10);

    // Frozen default smoothness = 0.70 baseline from docs/P2-DEMO-REVIEW.md:129.
    const defaultParams = deriveSpringParams(0.7);
    expect(defaultParams.quantized).toBe(0.7);
    expect(defaultParams.mass).toBe(1.0);
    expect(defaultParams.stiffness).toBeCloseTo(472, 10);
    expect(defaultParams.damping).toBeCloseTo(2 * Math.sqrt(472) * 0.98, 10);
    expect(defaultParams.damping).toBeCloseTo(42.58, 2);

    const engine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.1, y: 0.2 }, inBounds: true, kind: 'move' },
        { time: 0.1, location: { x: 0.5, y: 0.6 }, inBounds: true, kind: 'move' },
      ]),
    );

    const baseCfg = { style: 'system' as const, clickRipple: false, autoHideIdle: false };
    engine.evaluate(0.05, { smoothness: 0.51, ...baseCfg }); // quant 0.50 -> miss (1)
    engine.evaluate(0.05, { smoothness: 0.49, ...baseCfg }); // quant 0.50 -> hit (1)
    expect(engine.bakeCount).toBe(1);
    expect(engine.cacheSize).toBe(1);

    engine.evaluate(0.05, { smoothness: 0.8, ...baseCfg }); // quant 0.80 -> miss (2)
    expect(engine.bakeCount).toBe(2);
    expect(engine.cacheSize).toBe(2);

    // Touch 0.50 so 0.80 becomes LRU
    engine.evaluate(0.05, { smoothness: 0.5, ...baseCfg }); // hit (2)
    engine.evaluate(0.05, { smoothness: 0.2, ...baseCfg }); // quant 0.20 -> miss (3), evicts 0.80
    expect(engine.bakeCount).toBe(3);
    expect(engine.cacheSize).toBe(2);

    engine.evaluate(0.05, { smoothness: 0.5, ...baseCfg }); // still cached -> hit (3)
    expect(engine.bakeCount).toBe(3);

    engine.evaluate(0.05, { smoothness: 0.8, ...baseCfg }); // evicted -> miss (4)
    expect(engine.bakeCount).toBe(4);
  });

  test('returns valid smoothed position even when cursor style is hidden', () => {
    const engine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.2, y: 0.3 }, inBounds: true, kind: 'move' },
        { time: 0.1, location: { x: 0.7, y: 0.8 }, inBounds: true, kind: 'leftClick' },
        { time: 0.2, location: { x: 0.9, y: 0.9 }, inBounds: true, kind: 'move' },
      ]),
    );

    const visible = engine.evaluate(0.1, {
      smoothness: 0.6,
      style: 'system',
      clickRipple: true,
      autoHideIdle: false,
    });
    const hidden = engine.evaluate(0.1, {
      smoothness: 0.6,
      style: 'hidden',
      clickRipple: true,
      autoHideIdle: false,
    });

    expect(hidden.opacity).toBe(0);
    expect(hidden.position).toEqual(visible.position);
    expect(hidden.position).toEqual({ x: 0.7, y: 0.8 });
    expect(Number.isFinite(hidden.rotationRadians)).toBe(true);
  });

  test('computes velocity cross-product tilt bounded strictly within 9 degrees', () => {
    expect(MAX_CURSOR_TILT_RADIANS).toBeCloseTo((9 * Math.PI) / 180, 12);

    // Stationary and collinear straight motion should produce zero tilt.
    const straightEvents: PointerEventRecord[] = [];
    for (let i = 0; i <= 20; i += 1) {
      const t = i * 0.02;
      straightEvents.push({ time: t, location: { x: 0.1 + t * 0.5, y: 0.5 }, inBounds: true, kind: 'move' });
    }
    const straightEngine = new PointerTrackEngine(makeTrack(straightEvents));
    const straightEval = straightEngine.evaluate(0.25, {
      smoothness: 0.0,
      style: 'system',
      clickRipple: false,
      autoHideIdle: false,
    });
    expect(Math.abs(straightEval.rotationRadians)).toBeLessThan(1e-6);

    // Sharp 90-degree high-speed turn should produce non-zero tilt strictly <= 9 degrees.
    const turnEvents: PointerEventRecord[] = [
      { time: 0.0, location: { x: 0.0, y: 0.0 }, inBounds: true, kind: 'move' },
      { time: 0.08, location: { x: 1.0, y: 0.0 }, inBounds: true, kind: 'move' },
      { time: 0.16, location: { x: 1.0, y: 1.0 }, inBounds: true, kind: 'move' },
      { time: 0.24, location: { x: 0.0, y: 1.0 }, inBounds: true, kind: 'move' },
      { time: 0.32, location: { x: 0.0, y: 0.0 }, inBounds: true, kind: 'move' },
    ];
    const turnEngine = new PointerTrackEngine(makeTrack(turnEvents));
    let maxObserved = 0;
    for (let t = 0.0; t <= 0.32; t += 0.01) {
      const ev = turnEngine.evaluate(t, {
        smoothness: 0.2,
        style: 'system',
        clickRipple: false,
        autoHideIdle: false,
      });
      expect(Math.abs(ev.rotationRadians)).toBeLessThanOrEqual(MAX_CURSOR_TILT_RADIANS);
      maxObserved = Math.max(maxObserved, Math.abs(ev.rotationRadians));
    }
    expect(maxObserved).toBeGreaterThan(0.01);
  });

  test('smoothly eases pressScale down to 0.86 on left/right click and rebounds to 1.0 on release', () => {
    const engine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'move' },
        { time: 1.0, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'leftClick' },
        { time: 1.2, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'leftUp' },
        { time: 2.0, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'rightClick' },
        { time: 2.2, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'rightUp' },
      ]),
    );
    const cfg = { smoothness: 0.5, style: 'system' as const, clickRipple: false, autoHideIdle: false };

    const atDown = engine.evaluate(1.0, cfg);
    const midDown = engine.evaluate(1.03, cfg);
    const fullDown = engine.evaluate(1.1, cfg);
    const midUp = engine.evaluate(1.27, cfg);
    const fullUp = engine.evaluate(1.5, cfg);

    expect(atDown.isPressed).toBe(true);
    expect(atDown.pressScale).toBeCloseTo(1.0, 6);
    expect(midDown.pressScale).toBeLessThan(1.0);
    expect(midDown.pressScale).toBeGreaterThan(0.86);
    expect(fullDown.pressScale).toBeCloseTo(0.86, 6);
    expect(midUp.isPressed).toBe(false);
    expect(midUp.pressScale).toBeGreaterThan(0.86);
    expect(midUp.pressScale).toBeLessThan(1.0);
    expect(fullUp.pressScale).toBeCloseTo(1.0, 6);

    // Right click follows the same smooth press/release curve.
    const rMidDown = engine.evaluate(2.03, cfg);
    const rFullDown = engine.evaluate(2.1, cfg);
    const rMidUp = engine.evaluate(2.27, cfg);
    expect(rMidDown.pressScale).toBeLessThan(1.0);
    expect(rMidDown.pressScale).toBeGreaterThan(0.86);
    expect(rFullDown.pressScale).toBeCloseTo(0.86, 6);
    expect(rMidUp.pressScale).toBeGreaterThan(0.86);
    expect(rMidUp.pressScale).toBeLessThan(1.0);
  });

  test('handles autoHideIdle 2.0s threshold, 0.003 deadzone, 200ms fade-out, 120ms fade-in, and button interruption', () => {
    expect(IDLE_HIDE_DELAY_SEC).toBe(2.0);
    expect(IDLE_MOVE_DEADZONE).toBe(0.003);
    expect(IDLE_FADE_OUT_SEC).toBe(0.2);
    expect(IDLE_FADE_IN_SEC).toBe(0.12);

    const engine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'move' },
        // Cumulative micro-drift 0.002 (< 0.003) over 2.0s with no button events.
        { time: 1.0, location: { x: 0.501, y: 0.5 }, inBounds: true, kind: 'move' },
        { time: 2.0, location: { x: 0.502, y: 0.5 }, inBounds: true, kind: 'move' },
        // Wake-up move of 0.005 (>= 0.003) at t = 2.5s.
        { time: 2.5, location: { x: 0.507, y: 0.5 }, inBounds: true, kind: 'move' },
      ]),
    );
    const idleCfg = { smoothness: 0.7, style: 'system' as const, clickRipple: false, autoHideIdle: true };
    const visibleCfg = { smoothness: 0.7, style: 'system' as const, clickRipple: false, autoHideIdle: false };

    // Before 2.0s -> still opaque.
    expect(engine.evaluate(1.9, idleCfg).opacity).toBe(1);
    expect(engine.evaluate(2.0, idleCfg).opacity).toBeCloseTo(1, 6);

    // At +0.1s into 200ms fade-out -> strictly between 0 and 1.
    const fadingMid = engine.evaluate(2.1, idleCfg);
    expect(fadingMid.opacity).toBeGreaterThan(0);
    expect(fadingMid.opacity).toBeLessThan(1);
    expect(fadingMid.opacity).toBeCloseTo(0.5, 4);

    // At +0.2s -> fully faded out (0), while position stays equal to smoothed position.
    const faded = engine.evaluate(2.2, idleCfg);
    const refVisible = engine.evaluate(2.2, visibleCfg);
    expect(faded.opacity).toBe(0);
    expect(faded.position).toEqual(refVisible.position);

    // When autoHideIdle is false, never fades out.
    expect(refVisible.opacity).toBe(1);

    // At t = 2.5s move >= 0.003 wakes cursor; fades in over 120ms (to 2.62s).
    const wakeMid = engine.evaluate(2.56, idleCfg);
    expect(wakeMid.opacity).toBeGreaterThan(0);
    expect(wakeMid.opacity).toBeLessThan(1);
    expect(wakeMid.opacity).toBeCloseTo(0.5, 4);
    expect(engine.evaluate(2.62, idleCfg).opacity).toBeCloseTo(1, 6);

    // Button press/release interrupts idle even with zero displacement.
    const btnEngine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.3, y: 0.3 }, inBounds: true, kind: 'move' },
        { time: 1.5, location: { x: 0.3, y: 0.3 }, inBounds: true, kind: 'leftClick' },
        { time: 1.6, location: { x: 0.3, y: 0.3 }, inBounds: true, kind: 'leftUp' },
      ]),
    );
    expect(btnEngine.evaluate(2.5, idleCfg).opacity).toBe(1);
    expect(btnEngine.evaluate(3.5, idleCfg).opacity).toBe(1);
    // Idle starts at 1.6 + 2.0 = 3.6s, fully faded at 3.8s.
    expect(btnEngine.evaluate(3.7, idleCfg).opacity).toBeCloseTo(0.5, 4);
    expect(btnEngine.evaluate(3.8, idleCfg).opacity).toBe(0);

    // Mid-fade-out interruption fades in from the current opacity (not 0).
    const midWakeEngine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.4, y: 0.4 }, inBounds: true, kind: 'move' },
        { time: 2.1, location: { x: 0.41, y: 0.4 }, inBounds: true, kind: 'move' },
      ]),
    );
    const atInterrupt = midWakeEngine.evaluate(2.1, idleCfg);
    expect(atInterrupt.opacity).toBeCloseTo(0.5, 4);
    const halfRecover = midWakeEngine.evaluate(2.16, idleCfg);
    expect(halfRecover.opacity).toBeCloseTo(0.75, 4);
    expect(midWakeEngine.evaluate(2.22, idleCfg).opacity).toBeCloseTo(1, 6);
  });

  test('covers overlapping left/right clicks, exact 0.003 deadzone with float drift, and empty track', () => {
    const cfg = { smoothness: 0.5, style: 'system' as const, clickRipple: false, autoHideIdle: true };

    // Empty track returns center fallback with inBounds=false so callers suppress ghost cursor.
    const emptyEngine = new PointerTrackEngine(makeTrack([]));
    const emptyEval = emptyEngine.evaluate(1.0, cfg);
    expect(emptyEval.inBounds).toBe(false);
    expect(emptyEval.position).toEqual({ x: 0.5, y: 0.5 });
    expect(emptyEval.pressScale).toBe(1);
    expect(emptyEval.rotationRadians).toBe(0);

    // Overlapping left and right press remains pressed until both buttons release.
    const overlapEngine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'move' },
        { time: 1.0, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'leftClick' },
        { time: 1.08, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'rightClick' },
        { time: 1.15, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'leftUp' },
        { time: 1.3, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'rightUp' },
      ]),
    );
    expect(overlapEngine.evaluate(1.2, cfg).isPressed).toBe(true);
    expect(overlapEngine.evaluate(1.2, cfg).pressScale).toBeCloseTo(0.86, 6);
    expect(overlapEngine.evaluate(1.37, cfg).isPressed).toBe(false);
    expect(overlapEngine.evaluate(1.37, cfg).pressScale).toBeGreaterThan(0.86);
    expect(overlapEngine.evaluate(1.37, cfg).pressScale).toBeLessThan(1.0);
    expect(overlapEngine.evaluate(1.5, cfg).pressScale).toBeCloseTo(1.0, 6);

    // Exact 0.003 displacement with IEEE 754 drift (0.103 - 0.1 === 0.0029999999999999996) stays active.
    const exactDeadzoneEngine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.1, y: 0.5 }, inBounds: true, kind: 'move' },
        { time: 1.0, location: { x: 0.103, y: 0.5 }, inBounds: true, kind: 'move' },
      ]),
    );
    expect(exactDeadzoneEngine.evaluate(2.5, cfg).opacity).toBe(1);
    // Once the 1.0s move exits the 2.0s window at t = 3.0s, cursor fades out over 0.2s.
    expect(exactDeadzoneEngine.evaluate(3.1, cfg).opacity).toBeCloseTo(0.5, 4);
    expect(exactDeadzoneEngine.evaluate(3.2, cfg).opacity).toBe(0);
  });

  test('bridges discontinuous ripple-delete cut within +-90ms using quintic SmootherStep and reuses bake cache', () => {
    expect(CUT_BRIDGE_HALF_WINDOW).toBe(0.09);

    const engine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.1, y: 0.2 }, inBounds: true, kind: 'move' },
        { time: 2.0, location: { x: 0.1, y: 0.2 }, inBounds: true, kind: 'move' },
        { time: 5.0, location: { x: 0.9, y: 0.8 }, inBounds: true, kind: 'move' },
        { time: 7.0, location: { x: 0.9, y: 0.8 }, inBounds: true, kind: 'move' },
      ]),
    );
    const map = new TimelineMap([
      { id: 'c1', label: 'Clip 1', sourceStart: 0.0, sourceEnd: 2.0 },
      { id: 'c2', label: 'Clip 2', sourceStart: 5.0, sourceEnd: 7.0 },
    ]);
    const cfg = { smoothness: 0.7, style: 'system' as const, clickRipple: false, autoHideIdle: false };
    const tCut = 2.0;

    const pPrev = engine.evaluate(2.0, cfg).position;
    const pNext = engine.evaluate(5.0, cfg).position;

    const beforeWindow = engine.evaluateAtOutput(tCut - 0.15, map, cfg).position;
    expect(beforeWindow).toEqual(engine.evaluate(tCut - 0.15, cfg).position);

    const startWindow = engine.evaluateAtOutput(tCut - 0.09, map, cfg).position;
    expect(startWindow.x).toBeCloseTo(pPrev.x, 10);
    expect(startWindow.y).toBeCloseTo(pPrev.y, 10);

    const midWindow = engine.evaluateAtOutput(tCut, map, cfg).position;
    expect(midWindow.x).toBeCloseTo((pPrev.x + pNext.x) * 0.5, 10);
    expect(midWindow.y).toBeCloseTo((pPrev.y + pNext.y) * 0.5, 10);

    const quarterU = 0.25;
    const quarterWeight = quinticSmootherStep(quarterU);
    const quarterWindow = engine.evaluateAtOutput(tCut - 0.045, map, cfg).position;
    expect(quarterWindow.x).toBeCloseTo(pPrev.x + (pNext.x - pPrev.x) * quarterWeight, 10);
    expect(quarterWindow.y).toBeCloseTo(pPrev.y + (pNext.y - pPrev.y) * quarterWeight, 10);

    const endWindow = engine.evaluateAtOutput(tCut + 0.09, map, cfg).position;
    expect(endWindow.x).toBeCloseTo(pNext.x, 10);
    expect(endWindow.y).toBeCloseTo(pNext.y, 10);

    const afterWindow = engine.evaluateAtOutput(tCut + 0.15, map, cfg).position;
    expect(afterWindow).toEqual(engine.evaluate(5.15, cfg).position);

    // Strictly monotonic across the 180ms transition window.
    let prevX = -Infinity;
    let prevY = -Infinity;
    for (let i = 0; i <= 18; i += 1) {
      const t = tCut - 0.09 + i * 0.01;
      const pos = engine.evaluateAtOutput(t, map, cfg).position;
      expect(pos.x).toBeGreaterThanOrEqual(prevX);
      expect(pos.y).toBeGreaterThanOrEqual(prevY);
      prevX = pos.x;
      prevY = pos.y;
    }

    // Must reuse the single quantized smoothness bake.
    expect(engine.bakeCount).toBe(1);
  });

  test('does not bridge source-continuous split cuts (split without ripple delete)', () => {
    const events: PointerEventRecord[] = [];
    for (let i = 0; i <= 40; i += 1) {
      const t = i * 0.1;
      events.push({ time: t, location: { x: t / 4, y: 0.5 }, inBounds: true, kind: 'move' });
    }
    const engine = new PointerTrackEngine(makeTrack(events));
    const map = new TimelineMap([
      { id: 'c1', label: 'Clip 1', sourceStart: 0.0, sourceEnd: 2.0 },
      { id: 'c2', label: 'Clip 2', sourceStart: 2.0, sourceEnd: 4.0 },
    ]);
    const cfg = { smoothness: 0.5, style: 'system' as const, clickRipple: false, autoHideIdle: false };

    for (const t of [1.91, 1.95, 2.0, 2.05, 2.09]) {
      const atOutput = engine.evaluateAtOutput(t, map, cfg);
      const direct = engine.evaluate(t, cfg);
      expect(atOutput.position).toEqual(direct.position);
    }
  });

  test('isolates clickPhase ripples strictly inside current clip source range', () => {
    const engine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.2, y: 0.2 }, inBounds: true, kind: 'move' },
        // Click 0.10s before c1 sourceEnd (< CLICK_RIPPLE_DURATION = 0.42s).
        { time: 1.9, location: { x: 0.2, y: 0.2 }, inBounds: true, kind: 'leftClick' },
        { time: 1.95, location: { x: 0.2, y: 0.2 }, inBounds: true, kind: 'leftUp' },
        { time: 2.0, location: { x: 0.2, y: 0.2 }, inBounds: true, kind: 'move' },
        { time: 4.0, location: { x: 0.8, y: 0.8 }, inBounds: true, kind: 'move' },
      ]),
    );
    const map = new TimelineMap([
      { id: 'c1', label: 'Clip 1', sourceStart: 0.0, sourceEnd: 2.0 },
      // Continuous split or small jump: still must not leak ripple from c1 into c2.
      { id: 'c2', label: 'Clip 2', sourceStart: 2.05, sourceEnd: 4.0 },
    ]);
    const cfg = { smoothness: 0.5, style: 'system' as const, clickRipple: true, autoHideIdle: false };

    const endOfC1 = engine.evaluateAtOutput(1.98, map, cfg);
    expect(endOfC1.clickPhase).toBeCloseTo(0.08 / CLICK_RIPPLE_DURATION, 6);

    const startOfC2 = engine.evaluateAtOutput(2.0, map, cfg);
    expect(startOfC2.clickPhase).toBeNull();

    const soonInC2 = engine.evaluateAtOutput(2.1, map, cfg);
    expect(soonInC2.clickPhase).toBeNull();

    // Legacy evaluate(sourceTime, config) stays backward compatible without clip isolation.
    expect(engine.evaluate(2.05, cfg).clickPhase).toBeCloseTo(0.15 / CLICK_RIPPLE_DURATION, 6);

    // Click occurring inside a ripple-deleted source interval [2.0, 5.0] must never leak into c2.
    const deletedClickEngine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.2, y: 0.2 }, inBounds: true, kind: 'move' },
        { time: 2.0, location: { x: 0.2, y: 0.2 }, inBounds: true, kind: 'move' },
        // Click 0.10s before c2.sourceStart = 5.0 inside the deleted range [2.0, 5.0].
        { time: 4.9, location: { x: 0.6, y: 0.6 }, inBounds: true, kind: 'leftClick' },
        { time: 4.95, location: { x: 0.6, y: 0.6 }, inBounds: true, kind: 'leftUp' },
        { time: 5.0, location: { x: 0.8, y: 0.8 }, inBounds: true, kind: 'move' },
        { time: 7.0, location: { x: 0.8, y: 0.8 }, inBounds: true, kind: 'move' },
      ]),
    );
    const deletedMap = new TimelineMap([
      { id: 'c1', label: 'Clip 1', sourceStart: 0.0, sourceEnd: 2.0 },
      { id: 'c2', label: 'Clip 2', sourceStart: 5.0, sourceEnd: 7.0 },
    ]);
    expect(deletedClickEngine.evaluateAtOutput(2.0, deletedMap, cfg).clickPhase).toBeNull();
    expect(deletedClickEngine.evaluateAtOutput(2.15, deletedMap, cfg).clickPhase).toBeNull();
    expect(deletedClickEngine.evaluate(5.0, cfg).clickPhase).toBeCloseTo(0.1 / CLICK_RIPPLE_DURATION, 6);
  });

  test('isolates pressScale and isPressed across cuts including unclosed press, rebound, and orphan up', () => {
    const cfg = { smoothness: 0.5, style: 'system' as const, clickRipple: false, autoHideIdle: false };

    // Case 1: unclosed leftClick before cut + orphan leftUp at start of c2.
    const unclosedEngine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'move' },
        { time: 1.8, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'leftClick' },
        { time: 5.05, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'leftUp' },
        { time: 6.0, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'move' },
      ]),
    );
    const map = new TimelineMap([
      { id: 'c1', label: 'Clip 1', sourceStart: 0.0, sourceEnd: 2.0 },
      { id: 'c2', label: 'Clip 2', sourceStart: 5.0, sourceEnd: 6.0 },
    ]);

    expect(unclosedEngine.evaluateAtOutput(1.95, map, cfg).isPressed).toBe(true);
    expect(unclosedEngine.evaluateAtOutput(1.95, map, cfg).pressScale).toBeCloseTo(0.86, 6);

    const c2Start = unclosedEngine.evaluateAtOutput(2.0, map, cfg);
    expect(c2Start.isPressed).toBe(false);
    expect(c2Start.pressScale).toBe(1);

    const c2AfterOrphanUp = unclosedEngine.evaluateAtOutput(2.06, map, cfg);
    expect(c2AfterOrphanUp.isPressed).toBe(false);
    expect(c2AfterOrphanUp.pressScale).toBe(1);

    // Legacy evaluate(sourceTime, config) still reflects unclosed press across raw timeline.
    expect(unclosedEngine.evaluate(5.0, cfg).isPressed).toBe(true);

    // Case 2: release rebound (0.14s) in progress across cut does not leak into c2.
    const reboundEngine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'move' },
        { time: 1.8, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'leftClick' },
        { time: 1.98, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'leftUp' },
        { time: 3.0, location: { x: 0.5, y: 0.5 }, inBounds: true, kind: 'move' },
      ]),
    );
    const reboundMap = new TimelineMap([
      { id: 'c1', label: 'Clip 1', sourceStart: 0.0, sourceEnd: 2.0 },
      { id: 'c2', label: 'Clip 2', sourceStart: 2.0, sourceEnd: 3.0 },
    ]);
    const c1Rebounding = reboundEngine.evaluateAtOutput(1.99, reboundMap, cfg);
    expect(c1Rebounding.pressScale).toBeLessThan(1);

    const c2NoRebound = reboundEngine.evaluateAtOutput(2.0, reboundMap, cfg);
    expect(c2NoRebound.isPressed).toBe(false);
    expect(c2NoRebound.pressScale).toBe(1);
  });

  test('preserves normal click ripple and press rebound aligned with current clip sourceStart', () => {
    const engine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.2, y: 0.2 }, inBounds: true, kind: 'move' },
        { time: 5.0, location: { x: 0.8, y: 0.8 }, inBounds: true, kind: 'leftClick' },
        { time: 5.1, location: { x: 0.8, y: 0.8 }, inBounds: true, kind: 'leftUp' },
        { time: 6.0, location: { x: 0.8, y: 0.8 }, inBounds: true, kind: 'move' },
      ]),
    );
    const map = new TimelineMap([
      { id: 'c1', label: 'Clip 1', sourceStart: 0.0, sourceEnd: 2.0 },
      { id: 'c2', label: 'Clip 2', sourceStart: 5.0, sourceEnd: 6.0 },
    ]);
    const cfg = { smoothness: 0.5, style: 'system' as const, clickRipple: true, autoHideIdle: false };

    const atStart = engine.evaluateAtOutput(2.0, map, cfg);
    expect(atStart.clickPhase).toBe(0);
    expect(atStart.isPressed).toBe(true);

    const midPress = engine.evaluateAtOutput(2.04, map, cfg);
    expect(midPress.pressScale).toBeLessThan(1);
    expect(midPress.pressScale).toBeGreaterThanOrEqual(0.86);

    const midRebound = engine.evaluateAtOutput(2.15, map, cfg);
    expect(midRebound.isPressed).toBe(false);
    expect(midRebound.pressScale).toBeGreaterThan(0.86);
    expect(midRebound.pressScale).toBeLessThan(1);
    expect(midRebound.clickPhase).toBeCloseTo(0.15 / CLICK_RIPPLE_DURATION, 6);
  });

  test('uses filtered TimelineMap segment order with zero-duration clips and clamps overlapping short-clip bridge windows', () => {
    const engine = new PointerTrackEngine(
      makeTrack([
        { time: 0.0, location: { x: 0.0, y: 0.0 }, inBounds: true, kind: 'move' },
        { time: 1.0, location: { x: 0.0, y: 0.0 }, inBounds: true, kind: 'move' },
        { time: 5.0, location: { x: 1.0, y: 0.0 }, inBounds: true, kind: 'move' },
        { time: 6.0, location: { x: 1.0, y: 0.0 }, inBounds: true, kind: 'move' },
        { time: 9.0, location: { x: 1.0, y: 1.0 }, inBounds: true, kind: 'move' },
        { time: 10.0, location: { x: 1.0, y: 1.0 }, inBounds: true, kind: 'move' },
      ]),
    );
    const cfg = { smoothness: 0.0, style: 'system' as const, clickRipple: false, autoHideIdle: false };

    // Zero-duration clips are filtered out by TimelineMap, so clipIndex diverges from segments index.
    const filteredMap = new TimelineMap([
      { id: 'c1', label: 'Clip 1', sourceStart: 0.0, sourceEnd: 1.0 },
      { id: 'empty-1', label: 'Empty 1', sourceStart: 2.0, sourceEnd: 2.0 },
      { id: 'empty-2', label: 'Empty 2', sourceStart: 3.0, sourceEnd: 3.0 },
      { id: 'c2', label: 'Clip 2', sourceStart: 5.0, sourceEnd: 6.0 },
    ]);
    const p1 = engine.evaluate(1.0, cfg).position;
    const p5 = engine.evaluate(5.0, cfg).position;
    const midFiltered = engine.evaluateAtOutput(1.0, filteredMap, cfg);
    expect(midFiltered.position.x).toBeCloseTo((p1.x + p5.x) * 0.5, 10);
    expect(Number.isFinite(midFiltered.position.x)).toBe(true);

    // Extremely short middle clip (0.08s < 0.18s) with discontinuous cuts on both sides.
    const shortMap = new TimelineMap([
      { id: 'c1', label: 'Clip 1', sourceStart: 0.0, sourceEnd: 1.0 },
      { id: 'short', label: 'Short', sourceStart: 5.0, sourceEnd: 5.08 },
      { id: 'c3', label: 'Clip 3', sourceStart: 9.0, sourceEnd: 10.0 },
    ]);
    for (let i = 0; i <= 40; i += 1) {
      const t = 0.9 + i * 0.008;
      const pos = engine.evaluateAtOutput(t, shortMap, cfg).position;
      expect(Number.isFinite(pos.x)).toBe(true);
      expect(Number.isFinite(pos.y)).toBe(true);
    }
    // Left cut at 1.0 and right cut at 1.08 are each clamped to half-window 0.04s -> midpoint weight 0.5.
    const p508 = engine.evaluate(5.08, cfg).position;
    const p9 = engine.evaluate(9.0, cfg).position;
    expect(engine.evaluateAtOutput(1.0, shortMap, cfg).position.x).toBeCloseTo(
      (p1.x + p5.x) * 0.5,
      10,
    );
    expect(engine.evaluateAtOutput(1.08, shortMap, cfg).position.y).toBeCloseTo(
      (p508.y + p9.y) * 0.5,
      10,
    );

    // Empty timeline map falls back cleanly without throwing.
    const emptyMap = new TimelineMap([]);
    expect(engine.evaluateAtOutput(0.5, emptyMap, cfg)).toEqual(engine.evaluate(0, cfg));
  });
});

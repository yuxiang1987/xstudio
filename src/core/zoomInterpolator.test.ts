// @ts-expect-error -- @types/bun is not installed in package.json.
import { describe, expect, test } from 'bun:test';
import type { ZoomClip } from './types';
import {
  computeCardHomography,
  computeCardHomographyInverse,
  computeMotion3DTargetAngles,
  evaluateZoomMotionState,
  getMotion3DMaxAngle,
  invertMat3,
  projectPointByHomography,
  type Mat3,
} from './zoomInterpolator';

function multiplyMat3(a: Mat3, b: Mat3): Mat3 {
  return [
    a[0] * b[0] + a[1] * b[3] + a[2] * b[6],
    a[0] * b[1] + a[1] * b[4] + a[2] * b[7],
    a[0] * b[2] + a[1] * b[5] + a[2] * b[8],
    a[3] * b[0] + a[4] * b[3] + a[5] * b[6],
    a[3] * b[1] + a[4] * b[4] + a[5] * b[7],
    a[3] * b[2] + a[4] * b[5] + a[5] * b[8],
    a[6] * b[0] + a[7] * b[3] + a[8] * b[6],
    a[6] * b[1] + a[7] * b[4] + a[8] * b[7],
    a[6] * b[2] + a[7] * b[5] + a[8] * b[8],
  ];
}

// Golden reference vector shared identically with Rust `scene_eval::tests`.
const GOLDEN_AUTO_H: Mat3 = [
  1.637433095058764,
  0.024800754039224646,
  167.33591078120264,
  0.016660728433764177,
  1.6114656207909333,
  96.90713273824127,
  0.00004591667944539035,
  0.000024810539172725535,
  0.9712611482895768,
];

const GOLDEN_AUTO_H_INV: Mat3 = [
  0.6137348443154208,
  -0.007829540152414924,
  -104.95749886049991,
  -0.0046075835635891495,
  0.6215666202800662,
  -61.22269473019014,
  -0.00002889681063411985,
  -0.000015507566139197943,
  1.036115023923922,
];

describe('zoomInterpolator 2D/3D motion and 3x3 inverse homography', () => {
  test('maps intensity presets and directional tilt presets deterministically', () => {
    expect(getMotion3DMaxAngle('subtle')).toBe(7.0);
    expect(getMotion3DMaxAngle('default')).toBe(13.0);
    expect(getMotion3DMaxAngle('strong')).toBe(20.0);
    expect(getMotion3DMaxAngle(undefined)).toBe(13.0);

    // 2D mode always evaluates zero angles regardless of preset or custom values.
    const twoD = computeMotion3DTargetAngles(
      { motionType: '2d', intensity: 'strong', tiltPreset: 'left', rotateX: 15 },
      { x: 0.2, y: 0.8 },
    );
    expect(twoD).toEqual({ rotateX: 0, rotateY: 0, rotateZ: 0 });

    const left = computeMotion3DTargetAngles(
      { motionType: '3d', intensity: 'default', tiltPreset: 'left' },
      { x: 0.5, y: 0.5 },
    );
    expect(left.rotateX).toBeCloseTo(13.0 * 0.14, 9);
    expect(left.rotateY).toBeCloseTo(13.0 * 0.85, 9);
    expect(left.rotateZ).toBe(0);

    const right = computeMotion3DTargetAngles(
      { motionType: '3d', intensity: 'default', tiltPreset: 'right' },
      { x: 0.5, y: 0.5 },
    );
    expect(right.rotateX).toBeCloseTo(13.0 * 0.14, 9);
    expect(right.rotateY).toBeCloseTo(-13.0 * 0.85, 9);
    expect(right.rotateZ).toBe(0);

    const top = computeMotion3DTargetAngles(
      { motionType: '3d', intensity: 'strong', tiltPreset: 'top' },
      { x: 0.5, y: 0.5 },
    );
    expect(top.rotateX).toBeCloseTo(-20.0 * 0.72, 9);
    expect(top.rotateY).toBe(0);
    expect(top.rotateZ).toBe(0);

    const bottom = computeMotion3DTargetAngles(
      { motionType: '3d', intensity: 'subtle', tiltPreset: 'bottom' },
      { x: 0.5, y: 0.5 },
    );
    expect(bottom.rotateX).toBeCloseTo(7.0 * 0.72, 9);
    expect(bottom.rotateY).toBe(0);
    expect(bottom.rotateZ).toBe(0);
  });

  test('clamps custom Euler angles and zeros manual offset when mode is auto', () => {
    const clampedCustom = computeMotion3DTargetAngles(
      {
        motionType: '3d',
        tiltPreset: 'custom',
        rotateX: 40,
        rotateY: -99,
        rotateZ: 22,
      },
      { x: 0.5, y: 0.5 },
    );
    expect(clampedCustom).toEqual({ rotateX: 25, rotateY: -25, rotateZ: 15 });

    const autoClip: ZoomClip = {
      id: 'z-auto-3d',
      startTime: 0,
      endTime: 4,
      enterDuration: 1,
      exitDuration: 1,
      scale: 1.0, // Pure 3D perspective at 1.00x
      mode: 'auto',
      focus: { x: 0.2, y: 0.2 },
      origin: 'manual',
      easing: 'linear',
      motionType: '3d',
      intensity: 'default',
      tiltPreset: 'custom',
      rotateX: 20,
      rotateY: -10,
      rotateZ: 8,
      offsetX: 0.25,
      offsetY: -0.25,
    };

    const autoAtMidEnter = evaluateZoomMotionState([autoClip], 0.5, { x: 0.6, y: 0.4 });
    expect(autoAtMidEnter.scale).toBeCloseTo(1.0, 9);
    expect(autoAtMidEnter.progress).toBeCloseTo(0.5, 9);
    expect(autoAtMidEnter.rotateX).toBeCloseTo(10, 9);
    expect(autoAtMidEnter.rotateY).toBeCloseTo(-5, 9);
    expect(autoAtMidEnter.rotateZ).toBeCloseTo(4, 9);
    expect(autoAtMidEnter.offsetX).toBe(0);
    expect(autoAtMidEnter.offsetY).toBe(0);

    const fixedClip: ZoomClip = {
      ...autoClip,
      id: 'z-fixed-3d',
      mode: 'fixed',
      offsetX: 0.9,
      offsetY: -0.8,
    };
    const fixedAtMidEnter = evaluateZoomMotionState([fixedClip], 0.5, { x: 0.6, y: 0.4 });
    expect(fixedAtMidEnter.offsetX).toBeCloseTo(0.35 * 0.5, 9);
    expect(fixedAtMidEnter.offsetY).toBeCloseTo(-0.35 * 0.5, 9);
  });

  test('degenerates cleanly to exact 2D affine inverse when Euler angles are zero', () => {
    const params = {
      width: 1920,
      height: 1080,
      scale: 1.6,
      anchorX: 480,
      anchorY: 270,
      rotateX: 0,
      rotateY: 0,
      rotateZ: 0,
      offsetX: 0.1,
      offsetY: -0.05,
    };
    const h = computeCardHomography(params);
    expect(h[6]).toBe(0);
    expect(h[7]).toBe(0);
    expect(h[8]).toBe(1);

    const hInv = computeCardHomographyInverse(params);
    expect(hInv[6]).toBe(0);
    expect(hInv[7]).toBe(0);
    expect(hInv[8]).toBe(1);
    expect(hInv[0]).toBeCloseTo(1 / 1.6, 12);
    expect(hInv[4]).toBeCloseTo(1 / 1.6, 12);

    const identity = multiplyMat3(h, hInv);
    const expected = [1, 0, 0, 0, 1, 0, 0, 0, 1];
    for (let i = 0; i < 9; i++) {
      expect(Math.abs(identity[i] - expected[i])).toBeLessThan(1e-12);
    }
  });

  test('matches cross-language golden homography and roundtrips 4 corners within 1e-4 px', () => {
    const angles = computeMotion3DTargetAngles(
      { motionType: '3d', intensity: 'default', tiltPreset: 'auto' },
      { x: 0.25, y: 0.25 },
    );
    const progress = 0.75;
    const params = {
      width: 1920,
      height: 1080,
      scale: 1.6,
      anchorX: 480,
      anchorY: 270,
      rotateX: angles.rotateX * progress,
      rotateY: angles.rotateY * progress,
      rotateZ: angles.rotateZ * progress,
      offsetX: 0,
      offsetY: 0,
    };

    const h = computeCardHomography(params);
    const hInv = computeCardHomographyInverse(params);

    for (let i = 0; i < 9; i++) {
      expect(Math.abs(h[i] - GOLDEN_AUTO_H[i])).toBeLessThan(1e-6);
      expect(Math.abs(hInv[i] - GOLDEN_AUTO_H_INV[i])).toBeLessThan(1e-6);
    }

    const product = multiplyMat3(h, hInv);
    const identity = [1, 0, 0, 0, 1, 0, 0, 0, 1];
    for (let i = 0; i < 9; i++) {
      expect(Math.abs(product[i] - identity[i])).toBeLessThan(1e-9);
    }

    const corners: Array<[number, number]> = [
      [0, 0],
      [1920, 0],
      [1920, 1080],
      [0, 1080],
    ];
    for (const [px, py] of corners) {
      const fwd = projectPointByHomography(h, px, py);
      const back = projectPointByHomography(hInv, fwd.x, fwd.y);
      expect(Math.abs(back.x - px)).toBeLessThan(1e-4);
      expect(Math.abs(back.y - py)).toBeLessThan(1e-4);
    }
  });

  test('guards against singular or near-zero determinant matrices without NaN/Infinity', () => {
    expect(invertMat3([0, 0, 0, 0, 0, 0, 0, 0, 0])).toBeNull();
    const safeInv = computeCardHomographyInverse({
      width: 1920,
      height: 1080,
      scale: 0,
      anchorX: 960,
      anchorY: 540,
      rotateX: 10,
      rotateY: -10,
      rotateZ: 5,
    });
    for (const v of safeInv) {
      expect(Number.isFinite(v)).toBe(true);
    }
    expect(safeInv[6]).toBe(0);
    expect(safeInv[7]).toBe(0);
    expect(safeInv[8]).toBe(1);
  });
});

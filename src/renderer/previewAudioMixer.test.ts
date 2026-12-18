// @ts-expect-error -- @types/bun is not installed in package.json.
import { describe, expect, test } from 'bun:test';
import {
  DUCKING_ATTACK_SEC,
  DUCKING_MIN_GAIN,
  DUCKING_RELEASE_SEC,
  DUCKING_THRESHOLD_LINEAR,
  computePeakAmplitude,
  computeTargetDuckingGain,
  stepDuckingEnvelope,
  volumePercentToGain,
} from './previewAudioMixer';

describe('previewAudioMixer pure ducking & gain math', () => {
  test('maps 0%..150% volume to 0.0..1.5 linear gain without capping at 1.0', () => {
    expect(volumePercentToGain(0)).toBe(0);
    expect(volumePercentToGain(100)).toBe(1);
    expect(volumePercentToGain(150)).toBe(1.5);
    expect(volumePercentToGain(220)).toBe(1.5);
    expect(volumePercentToGain(-10)).toBe(0);
  });

  test('computes instantaneous peak amplitude across positive and negative samples', () => {
    expect(computePeakAmplitude([])).toBe(0);
    expect(computePeakAmplitude([0.01, -0.42, 0.25])).toBeCloseTo(0.42, 6);
  });

  test('returns 1.0 when ducking is disabled, mic track is absent, or level is at/below -35 dBFS', () => {
    expect(computeTargetDuckingGain(0.5, false, true)).toBe(1.0);
    expect(computeTargetDuckingGain(0.5, true, false)).toBe(1.0);
    expect(computeTargetDuckingGain(0, true, true)).toBe(1.0);
    expect(computeTargetDuckingGain(DUCKING_THRESHOLD_LINEAR, true, true)).toBe(1.0);
    expect(computeTargetDuckingGain(DUCKING_THRESHOLD_LINEAR * 0.9, true, true)).toBe(1.0);
  });

  test('applies 4:1 ratio above -35 dBFS and clamps maximum attenuation to -12 dB (independent of micVolume)', () => {
    // +8 dB above threshold at 4:1 => 6 dB reduction (gain ~ 0.5012)
    const plus8Db = DUCKING_THRESHOLD_LINEAR * Math.pow(10, 8 / 20);
    const gain6DbDown = computeTargetDuckingGain(plus8Db, true, true);
    expect(20 * Math.log10(gain6DbDown)).toBeCloseTo(-6, 4);

    // Note: computeTargetDuckingGain only reads raw pre-fader mic level, so micVolume = 0
    // still produces the exact same ducking reduction (verified by separate GainNode).
    expect(volumePercentToGain(0)).toBe(0);
    expect(gain6DbDown).toBeLessThan(1.0);

    // Full-scale 0 dBFS (~ +35 dB above threshold) would exceed -12 dB, so it clamps to -12 dB.
    const clampedGain = computeTargetDuckingGain(1.0, true, true);
    expect(clampedGain).toBeCloseTo(DUCKING_MIN_GAIN, 6);
    expect(20 * Math.log10(clampedGain)).toBeCloseTo(-12, 4);
  });

  test('follows 60ms attack and 350ms release exponential envelope curves', () => {
    expect(DUCKING_ATTACK_SEC).toBe(0.06);
    expect(DUCKING_RELEASE_SEC).toBe(0.35);

    const target = DUCKING_MIN_GAIN;
    // After one attack time constant (60ms), moves ~ (1 - 1/e) toward target.
    const afterOneAttack = stepDuckingEnvelope(1.0, target, 0.06);
    const expectedAttack = 1.0 + (target - 1.0) * (1 - Math.exp(-1));
    expect(afterOneAttack).toBeCloseTo(expectedAttack, 5);

    // After one release time constant (350ms), moves ~ (1 - 1/e) back toward 1.0.
    const afterOneRelease = stepDuckingEnvelope(target, 1.0, 0.35);
    const expectedRelease = target + (1.0 - target) * (1 - Math.exp(-1));
    expect(afterOneRelease).toBeCloseTo(expectedRelease, 5);

    // Zero or negative dt leaves gain unchanged.
    expect(stepDuckingEnvelope(0.5, 1.0, 0)).toBe(0.5);
    expect(stepDuckingEnvelope(0.5, 1.0, -0.1)).toBe(0.5);
  });
});

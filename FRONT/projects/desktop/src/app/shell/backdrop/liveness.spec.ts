import {
  FRAME_COST_DEFAULTS,
  FrameCostGuard,
  LIVENESS_DEFAULTS,
  LivenessEnvironment,
  LivenessPolicy,
} from './liveness';

const ACTIVE: LivenessEnvironment = { active: true, reducedMotion: false, motion: true };

describe('LivenessPolicy', () => {
  it('animates only for about four seconds after input, then stops requesting frames', () => {
    const policy = new LivenessPolicy();
    expect(LIVENESS_DEFAULTS.activeMs).toBe(4000);
    expect(policy.shouldAnimate(0, ACTIVE)).toBe(false);
    policy.poke(1000);
    expect(policy.shouldAnimate(1000, ACTIVE)).toBe(true);
    expect(policy.shouldAnimate(4999, ACTIVE)).toBe(true);
    expect(policy.shouldAnimate(5000, ACTIVE)).toBe(false);
  });

  it('extends the window with every input and never shortens it', () => {
    const policy = new LivenessPolicy();
    policy.poke(0);
    policy.poke(3000);
    expect(policy.shouldAnimate(6500, ACTIVE)).toBe(true);
    policy.poke(1000);
    expect(policy.shouldAnimate(6500, ACTIVE)).toBe(true);
    policy.reset();
    expect(policy.shouldAnimate(6500, ACTIVE)).toBe(false);
  });

  it('never animates while the window is inactive, with reduced motion or motion off', () => {
    const policy = new LivenessPolicy();
    policy.poke(0);
    expect(policy.shouldAnimate(10, { ...ACTIVE, active: false })).toBe(false);
    expect(policy.shouldAnimate(10, { ...ACTIVE, reducedMotion: true })).toBe(false);
    expect(policy.shouldAnimate(10, { ...ACTIVE, motion: false })).toBe(false);
    expect(policy.shouldAnimate(10, ACTIVE)).toBe(true);
  });

  it('caps drawing at 30 frames per second', () => {
    const policy = new LivenessPolicy();
    // 60 Hz display: every other frame is skipped.
    expect(policy.frameDue(16.7, 0)).toBe(false);
    expect(policy.frameDue(33.4, 0)).toBe(true);
    let drawn = 0;
    let last = Number.NEGATIVE_INFINITY;
    for (let i = 0; i < 120; i++) {
      const now = i * (1000 / 120);
      if (policy.frameDue(now, last)) {
        drawn++;
        last = now;
      }
    }
    // One second at 120 Hz.
    expect(drawn).toBeLessThanOrEqual(30);
    expect(drawn).toBeGreaterThanOrEqual(29);
  });

  it('takes other durations and caps', () => {
    const policy = new LivenessPolicy({ activeMs: 100, fps: 10 });
    policy.poke(0);
    expect(policy.shouldAnimate(99, ACTIVE)).toBe(true);
    expect(policy.shouldAnimate(100, ACTIVE)).toBe(false);
    expect(policy.frameDue(100, 0)).toBe(true);
    expect(policy.frameDue(90, 0)).toBe(false);
  });
});

describe('FrameCostGuard', () => {
  it('trips only after three consecutive frames over 50 ms', () => {
    const guard = new FrameCostGuard();
    expect(FRAME_COST_DEFAULTS).toEqual({ budgetMs: 50, strikes: 3 });
    expect(guard.record(80)).toBe(false);
    expect(guard.record(80)).toBe(false);
    expect(guard.record(20)).toBe(false);
    expect(guard.record(51)).toBe(false);
    expect(guard.record(60)).toBe(false);
    expect(guard.record(70)).toBe(true);
  });

  it('starts over after a reset', () => {
    const guard = new FrameCostGuard();
    guard.record(90);
    guard.record(90);
    guard.reset();
    expect(guard.record(90)).toBe(false);
    expect(guard.record(50)).toBe(false);
  });
});

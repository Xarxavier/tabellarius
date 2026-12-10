/** What the animation policy needs to know about the window and the user's preferences. */
export interface LivenessEnvironment {
  /** The window is shown, not minimized and focused. */
  readonly active: boolean;
  /** `prefers-reduced-motion: reduce`. */
  readonly reducedMotion: boolean;
  /** The "Animate the background" setting. */
  readonly motion: boolean;
}

export interface LivenessOptions {
  /** How long the background keeps animating after the last input or focus (ms). */
  readonly activeMs: number;
  /** Frame cap. */
  readonly fps: number;
}

export const LIVENESS_DEFAULTS: LivenessOptions = { activeMs: 4000, fps: 30 };

/**
 * When the animated background may draw. It animates only for a short while after the user
 * did something (input, focus) and only while the window is active, at most `fps` frames per
 * second; then it stops requesting frames until the next input. Reduced motion or the motion
 * setting turned off means it never animates (a still frame is drawn instead).
 *
 * Pure: the caller passes the clock, so the policy is testable without timers.
 */
export class LivenessPolicy {
  private readonly frameMs: number;
  private liveUntil = Number.NEGATIVE_INFINITY;

  constructor(private readonly options: LivenessOptions = LIVENESS_DEFAULTS) {
    this.frameMs = 1000 / options.fps;
  }

  /** Input or focus at `now`: keep animating until `now + activeMs`. */
  poke(now: number): void {
    this.liveUntil = Math.max(this.liveUntil, now + this.options.activeMs);
  }

  /** Stop at once (window hidden, settings changed to a still background). */
  reset(): void {
    this.liveUntil = Number.NEGATIVE_INFINITY;
  }

  /** Whether frames should still be requested at `now`. */
  shouldAnimate(now: number, env: LivenessEnvironment): boolean {
    if (!env.active || env.reducedMotion || !env.motion) return false;
    return now < this.liveUntil;
  }

  /** Whether a frame requested at `now` should draw, given the last one drawn at `last` (30 fps cap). */
  frameDue(now: number, last: number): boolean {
    // Half a millisecond of slack: requestAnimationFrame timestamps jitter around the vsync.
    return now - last >= this.frameMs - 0.5;
  }
}

export interface FrameCostOptions {
  /** A frame slower than this (ms) counts as over budget. */
  readonly budgetMs: number;
  /** This many over-budget frames in a row mean the GPU cannot keep up. */
  readonly strikes: number;
}

export const FRAME_COST_DEFAULTS: FrameCostOptions = { budgetMs: 50, strikes: 3 };

/**
 * Detects a GPU that cannot draw the shader in time (software rendering, weak integrated GPU):
 * `strikes` consecutive frames over `budgetMs` trip it. A frame within budget clears the count,
 * so one slow frame (a hitch, a window drag) never trips it. Pure, like `LivenessPolicy`.
 */
export class FrameCostGuard {
  private slow = 0;

  constructor(private readonly options: FrameCostOptions = FRAME_COST_DEFAULTS) {}

  /** Records how long a frame took; true once the GPU is too slow. */
  record(frameMs: number): boolean {
    this.slow = frameMs > this.options.budgetMs ? this.slow + 1 : 0;
    return this.slow >= this.options.strikes;
  }

  /** Forget the count (animation paused or restarted, variant changed). */
  reset(): void {
    this.slow = 0;
  }
}

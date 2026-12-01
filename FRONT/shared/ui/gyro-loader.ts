import { ChangeDetectionStrategy, Component, computed, input } from '@angular/core';

/** Circumference of the progress ring (r = 126). */
const RING_LENGTH = 2 * Math.PI * 126;

interface Particle {
  readonly angle: number;
  readonly delay: number;
  readonly duration: number;
  readonly violet: boolean;
}

const PARTICLES: readonly Particle[] = [
  { angle: 0, delay: 0, duration: 2.6, violet: false },
  { angle: 60, delay: -0.4, duration: 3, violet: true },
  { angle: 130, delay: -0.9, duration: 2.6, violet: false },
  { angle: 190, delay: -1.3, duration: 2.2, violet: true },
  { angle: 250, delay: -1.8, duration: 2.9, violet: false },
  { angle: 310, delay: -2.2, duration: 2.6, violet: true },
  { angle: 95, delay: -2.5, duration: 3.2, violet: false },
  { angle: 220, delay: -0.7, duration: 2.4, violet: true },
];

/**
 * Gyroscope sync loader: three rotating rings in 3D, a particle vortex falling into a pulsing
 * mail core, and an outer progress ring. Pure CSS animation; `progress` is 0..1.
 */
@Component({
  selector: 'tab-gyro-loader',
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <div class="gyro" aria-hidden="true">
      <svg class="gyro-ring" viewBox="0 0 260 260">
        <circle class="trk" cx="130" cy="130" r="126" />
        <circle
          class="val"
          cx="130"
          cy="130"
          r="126"
          [attr.stroke-dasharray]="ringLength"
          [style.stroke-dashoffset]="dashOffset()"
        />
      </svg>
      <div class="gyro-3d">
        <span class="ring r3"></span><span class="ring r1"></span><span class="ring r2"></span>
      </div>
      @for (p of particles; track $index) {
        <span
          class="p"
          [class.v]="p.violet"
          [style.--a]="p.angle + 'deg'"
          [style.--dl]="p.delay + 's'"
          [style.--d]="p.duration + 's'"
        ></span>
      }
      <span class="gyro-core">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">
          <rect x="3" y="5" width="18" height="14" rx="2" />
          <path d="m3 7 9 6 9-6" />
        </svg>
      </span>
    </div>
    <span class="gyro-pct">{{ percent() }}%</span>
  `,
  styles: `
    :host {
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 22px;
    }
    .gyro {
      position: relative;
      width: 260px;
      height: 260px;
      perspective: 800px;
    }
    .gyro-3d {
      position: absolute;
      inset: 0;
      transform-style: preserve-3d;
      transform: rotateX(12deg);
      animation: gyro-y 18s linear infinite;
    }
    .ring {
      position: absolute;
      border-radius: 50%;
      border: 2px solid transparent;
    }
    .r1 {
      inset: 30px;
      border-top-color: var(--hud-accent-1);
      border-left-color: color-mix(in srgb, var(--hud-accent-1) 35%, transparent);
      box-shadow: 0 0 calc(var(--hud-glow) * 18px) color-mix(in srgb, var(--hud-accent-1) 30%, transparent);
      transform: rotateX(72deg);
      animation: r1 3.2s linear infinite;
    }
    .r2 {
      inset: 46px;
      border-right-color: var(--hud-accent-2);
      border-bottom-color: color-mix(in srgb, var(--hud-accent-2) 35%, transparent);
      box-shadow: 0 0 calc(var(--hud-glow) * 18px) color-mix(in srgb, var(--hud-accent-2) 30%, transparent);
      transform: rotateY(72deg);
      animation: r2 4.4s linear infinite;
    }
    .r3 {
      inset: 16px;
      border: 1px dashed color-mix(in srgb, var(--hud-accent-1) 32%, transparent);
      transform: rotateX(-56deg) rotateY(32deg);
      animation: r3 10s linear infinite;
    }
    .gyro-core {
      position: absolute;
      left: 50%;
      top: 50%;
      width: 76px;
      height: 76px;
      margin: -38px 0 0 -38px;
      border-radius: 50%;
      display: flex;
      align-items: center;
      justify-content: center;
      color: #eafffb;
      background: radial-gradient(circle at 40% 35%, color-mix(in srgb, var(--hud-accent-1) 45%, #0a1022), #070b18 72%);
      box-shadow:
        0 0 0 1px color-mix(in srgb, var(--hud-accent-1) 45%, transparent),
        0 0 calc(var(--hud-glow) * 46px) color-mix(in srgb, var(--hud-accent-1) 40%, transparent);
      animation: pulse 2.4s ease-in-out infinite;
    }
    .gyro-core svg {
      width: 30px;
      height: 30px;
    }
    .p {
      position: absolute;
      left: 50%;
      top: 50%;
      width: 4px;
      height: 4px;
      margin: -2px 0 0 -2px;
      border-radius: 50%;
      background: var(--hud-accent-1);
      box-shadow: 0 0 6px var(--hud-accent-1);
      opacity: 0;
      animation: vortex var(--d, 2.6s) cubic-bezier(0.5, 0.05, 0.7, 0.5) infinite;
      animation-delay: var(--dl, 0s);
    }
    .p.v {
      background: var(--hud-accent-2);
      box-shadow: 0 0 6px var(--hud-accent-2);
    }
    .gyro-ring {
      position: absolute;
      inset: 0;
      transform: rotate(-90deg);
    }
    .gyro-ring circle {
      fill: none;
      stroke-width: 2;
    }
    .trk {
      stroke: var(--hud-tint-hover);
    }
    .val {
      stroke: var(--hud-accent-1);
      stroke-linecap: round;
      transition: stroke-dashoffset 0.12s linear;
      filter: drop-shadow(0 0 calc(var(--hud-glow) * 6px) var(--hud-accent-1));
    }
    .gyro-pct {
      font-family: var(--hud-font-mono);
      font-size: 12px;
      letter-spacing: 0.14em;
      color: var(--hud-accent-1);
    }
    @keyframes gyro-y {
      from {
        transform: rotateY(0) rotateX(12deg);
      }
      to {
        transform: rotateY(360deg) rotateX(12deg);
      }
    }
    @keyframes r1 {
      from {
        transform: rotateX(72deg) rotateZ(0);
      }
      to {
        transform: rotateX(72deg) rotateZ(360deg);
      }
    }
    @keyframes r2 {
      from {
        transform: rotateY(72deg) rotateZ(360deg);
      }
      to {
        transform: rotateY(72deg) rotateZ(0);
      }
    }
    @keyframes r3 {
      from {
        transform: rotateX(-56deg) rotateY(32deg) rotateZ(0);
      }
      to {
        transform: rotateX(-56deg) rotateY(32deg) rotateZ(360deg);
      }
    }
    @keyframes pulse {
      50% {
        box-shadow:
          0 0 0 1px color-mix(in srgb, var(--hud-accent-2) 55%, transparent),
          0 0 calc(var(--hud-glow) * 64px) color-mix(in srgb, var(--hud-accent-2) 40%, transparent);
      }
    }
    @keyframes vortex {
      0% {
        transform: rotate(var(--a, 0deg)) translateX(126px) scale(1);
        opacity: 0;
      }
      15% {
        opacity: 1;
      }
      100% {
        transform: rotate(calc(var(--a, 0deg) + 420deg)) translateX(30px) scale(0.4);
        opacity: 0;
      }
    }
    @media (prefers-reduced-motion: reduce) {
      .p {
        display: none;
      }
    }
  `,
})
export class GyroLoader {
  /** Overall progress, 0..1. */
  readonly progress = input(0);
  protected readonly ringLength = RING_LENGTH;
  protected readonly particles = PARTICLES;
  private readonly clamped = computed(() => Math.min(1, Math.max(0, this.progress())));
  protected readonly dashOffset = computed(() => (RING_LENGTH * (1 - this.clamped())).toFixed(1));
  protected readonly percent = computed(() => Math.round(this.clamped() * 100));
}

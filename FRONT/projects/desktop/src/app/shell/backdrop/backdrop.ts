import {
  afterNextRender,
  ChangeDetectionStrategy,
  Component,
  DestroyRef,
  effect,
  ElementRef,
  inject,
  signal,
  untracked,
  viewChild,
} from '@angular/core';
import { ToastService } from '@tab/ui';

import { I18n } from '../../i18n';
import { Appearance, BackgroundVariant } from '../appearance';
import { WindowState } from '../window-state';
import { createGlRenderer, GlRenderer } from './gl-renderer';
import { FrameCostGuard, LivenessPolicy } from './liveness';
import {
  BACKDROP_COLOR,
  buildConstellation,
  ConstellationScene,
  coverTransform,
  drawConstellation,
  drawMinimal,
  PointerState,
  SCENE_H,
  SCENE_W,
} from './scenes';

/** WebGL renders at this fraction of the window's CSS pixels (the shader is per pixel). */
export const GL_RESOLUTION = 0.55;
/** Canvas 2D layers render at CSS pixels, never at the device ratio (the overlay is soft light). */
const CANVAS_RESOLUTION = 1;
/** Remembered once the "no graphics acceleration" notice was shown. */
export const NO_GL_NOTICE_KEY = 'tabellarius.backdrop.noGlNotice';
/**
 * The starfield shader renders at full brightness when its intensity is 1 / this gain (it scales
 * by min(gain · intensity, gain)); the canvas opacity, min(1, gain · intensity), dims it instead.
 */
const INTENSITY_GAIN = 1.2;
/** Longest simulated step (s): after a pause the scene resumes instead of jumping ahead. */
const MAX_FRAME_DT_S = 0.05;
/** Per-frame easing of the light towards the mouse position. */
const POINTER_FOLLOW = 0.12;
/** Per-frame easing of the light's presence while the mouse is over the window. */
const POINTER_FADE_IN = 0.08;
/** Per-frame easing of the light's presence after the mouse left the window. */
const POINTER_FADE_OUT = 0.05;
/** The Constellation starfield is rendered again this long after the last resize (ms). */
const BASE_RERENDER_DELAY_MS = 180;
/** A lost Horizon WebGL context not restored within this time (ms) falls back to Minimal. */
const GL_RESTORE_TIMEOUT_MS = 3000;

/** The effective variant: a WebGL variant falls back to Minimal when WebGL is unavailable. */
export function effectiveVariant(
  variant: BackgroundVariant,
  glAvailable: boolean,
): BackgroundVariant {
  return !glAvailable && (variant === 'constellation' || variant === 'horizon')
    ? 'minimal'
    : variant;
}

/**
 * The animated background behind the whole window: Constellation (a still GPU starfield rendered
 * once, with a Canvas 2D light overlay animated on top), Horizon (a black hole drawn by a
 * shader), Minimal (Canvas 2D) or None.
 *
 * Kept cheap on purpose: WebGL renders at reduced resolution; frames are drawn only for a few
 * seconds after input or focus (`LivenessPolicy`), at most 30 per second, and never while the
 * window is hidden, minimized or unfocused; reduced motion and the motion setting give a still
 * frame. The Horizon WebGL context is created when that variant is shown and released when it
 * is left; Constellation keeps only a bitmap of its starfield, rendered again shortly after a
 * resize ends. Without WebGL (or only software WebGL, or a GPU too slow for the Horizon shader,
 * or a lost context that is not restored) the background falls back to Minimal, with a one-time
 * notice.
 */
@Component({
  selector: 'tab-backdrop',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { 'aria-hidden': 'true' },
  template: `
    <canvas #base class="layer"></canvas>
    <canvas #overlay class="layer"></canvas>
  `,
  styles: `
    :host {
      position: absolute;
      inset: 0;
      z-index: -1;
      overflow: hidden;
      pointer-events: none;
      contain: strict;
      background: ${BACKDROP_COLOR};
    }
    .layer,
    :host ::ng-deep canvas.gl {
      position: absolute;
      inset: 0;
      width: 100%;
      height: 100%;
      display: block;
    }
  `,
})
export class Backdrop {
  private readonly appearance = inject(Appearance);
  private readonly windowState = inject(WindowState);
  private readonly toasts = inject(ToastService);
  private readonly i18n = inject(I18n);
  private readonly host = inject(ElementRef<HTMLElement>);
  private readonly baseRef = viewChild.required<ElementRef<HTMLCanvasElement>>('base');
  private readonly overlayRef = viewChild.required<ElementRef<HTMLCanvasElement>>('overlay');

  private readonly policy = new LivenessPolicy();
  private readonly frameCost = new FrameCostGuard();
  /** False once WebGL failed (no context or no shader); never retried in this session. */
  private readonly glAvailable = signal(true);
  private readonly reducedMotion = signal(false);
  private ready = false;

  private base: CanvasRenderingContext2D | null = null;
  private overlay: CanvasRenderingContext2D | null = null;
  private glCanvas: HTMLCanvasElement | null = null;
  private gl: GlRenderer | null = null;
  private constellation: ConstellationScene | null = null;
  /** The variant whose static layer is on the base canvas, and for which size/intensity. */
  private baseKey = '';
  private width = 0;
  private height = 0;
  /** Pending debounced re-render of the base layer after a resize. */
  private baseTimer: ReturnType<typeof setTimeout> | null = null;
  /** Pending fallback while the Horizon context is lost and not restored yet. */
  private restoreTimer: ReturnType<typeof setTimeout> | null = null;

  private raf = 0;
  private lastDraw = Number.NEGATIVE_INFINITY;
  private lastTick = 0;
  /** When the last Horizon frame was drawn with the next frame already requested, else null. */
  private horizonDrawnAt: number | null = null;
  private time = 0;
  /** A still frame must be drawn (size, variant or intensity changed). */
  private dirty = true;
  private mouse: { x: number; y: number } | null = null;
  private readonly pointer: PointerState = { x: SCENE_W * 0.6, y: SCENE_H * 0.5, a: 0 };

  constructor() {
    const destroyRef = inject(DestroyRef);

    const motionQuery =
      typeof matchMedia === 'function' ? matchMedia('(prefers-reduced-motion: reduce)') : null;
    this.reducedMotion.set(motionQuery?.matches ?? false);
    const onMotion = (e: MediaQueryListEvent) => this.reducedMotion.set(e.matches);
    motionQuery?.addEventListener?.('change', onMotion);

    // Settings, availability and window activity: reconfigure and draw a fresh frame.
    effect(() => {
      const variant = this.variant();
      this.appearance.intensity();
      const motion = this.appearance.motion() && !this.reducedMotion();
      const active = this.windowState.active();
      untracked(() => {
        if (!this.ready) return;
        this.applyVariant(variant);
        this.frameCost.reset();
        this.horizonDrawnAt = null;
        if (!motion || !active) {
          this.policy.reset();
          this.pointer.a = 0;
        } else {
          this.policy.poke(performance.now());
        }
        this.invalidate();
      });
    });

    afterNextRender(() => {
      this.base = this.context(this.baseRef().nativeElement);
      this.overlay = this.context(this.overlayRef().nativeElement);
      this.ready = true;
      this.resize();
      this.applyVariant(this.variant());
      this.policy.poke(performance.now());
      this.invalidate();
    });

    const view = this.host.nativeElement.ownerDocument.defaultView as Window | null;
    const onInput = () => {
      if (!this.ready) return;
      this.policy.poke(performance.now());
      this.schedule();
    };
    const onPointer = (e: PointerEvent) => {
      // Cheap checks first: layout is read only when the pointer can light anything.
      if (!this.ready || !this.pointerLive()) return;
      const rect = (this.host.nativeElement as HTMLElement).getBoundingClientRect();
      const { scale, dx, dy } = coverTransform(rect.width, rect.height);
      this.mouse = {
        x: (e.clientX - rect.left - dx) / scale,
        y: (e.clientY - rect.top - dy) / scale,
      };
      onInput();
    };
    const onLeave = () => {
      this.mouse = null;
    };
    const opts: AddEventListenerOptions = { passive: true, capture: true };
    view?.addEventListener('pointermove', onPointer, opts);
    view?.addEventListener('pointerdown', onInput, opts);
    view?.addEventListener('keydown', onInput, opts);
    view?.addEventListener('wheel', onInput, opts);
    view?.document.documentElement.addEventListener('pointerleave', onLeave);

    const resizer =
      typeof ResizeObserver === 'function'
        ? new ResizeObserver(() => {
            if (!this.ready) return;
            this.resize();
            this.invalidate();
            this.scheduleBaseRender();
          })
        : null;
    resizer?.observe(this.host.nativeElement as HTMLElement);

    destroyRef.onDestroy(() => {
      motionQuery?.removeEventListener?.('change', onMotion);
      view?.removeEventListener('pointermove', onPointer, opts);
      view?.removeEventListener('pointerdown', onInput, opts);
      view?.removeEventListener('keydown', onInput, opts);
      view?.removeEventListener('wheel', onInput, opts);
      view?.document.documentElement.removeEventListener('pointerleave', onLeave);
      resizer?.disconnect();
      if (this.raf) cancelAnimationFrame(this.raf);
      if (this.baseTimer) clearTimeout(this.baseTimer);
      this.releaseGl();
    });
  }

  /** Whether the pointer light can move now (animation allowed and the window active). */
  private pointerLive(): boolean {
    return (
      this.windowState.active() &&
      this.appearance.motion() &&
      !this.reducedMotion() &&
      this.variant() !== 'none'
    );
  }

  /** The variant drawn now (the setting, or Minimal without WebGL). */
  private variant(): BackgroundVariant {
    return effectiveVariant(this.appearance.background(), this.glAvailable());
  }

  private context(canvas: HTMLCanvasElement): CanvasRenderingContext2D | null {
    try {
      return canvas.getContext('2d');
    } catch {
      return null;
    }
  }

  private resize(): void {
    const rect = (this.host.nativeElement as HTMLElement).getBoundingClientRect();
    this.width = Math.max(1, Math.round(rect.width));
    this.height = Math.max(1, Math.round(rect.height));
    const overlay = this.overlayRef().nativeElement;
    overlay.width = Math.round(this.width * CANVAS_RESOLUTION);
    overlay.height = Math.round(this.height * CANVAS_RESOLUTION);
    if (this.glCanvas) this.sizeGl(this.glCanvas);
    // The base bitmap is stretched to the new size until `scheduleBaseRender` renders it again.
  }

  /**
   * Renders the base layer at the new size once resizing has settled, never on every
   * ResizeObserver tick (the starfield is a full-window shader pass).
   */
  private scheduleBaseRender(): void {
    if (this.baseTimer) clearTimeout(this.baseTimer);
    this.baseTimer = setTimeout(() => {
      this.baseTimer = null;
      if (!this.ready) return;
      this.prepareBase(this.variant());
      this.invalidate();
    }, BASE_RERENDER_DELAY_MS);
  }

  private sizeGl(canvas: HTMLCanvasElement): void {
    canvas.width = Math.max(1, Math.round(this.width * GL_RESOLUTION));
    canvas.height = Math.max(1, Math.round(this.height * GL_RESOLUTION));
  }

  /** Creates or releases the Horizon WebGL context and prepares the static layer. */
  private applyVariant(variant: BackgroundVariant): void {
    if (variant === 'horizon') {
      // While the context is lost the canvas stays: `onGlRestored` brings the renderer back.
      if (!this.glCanvas) {
        const canvas = this.host.nativeElement.ownerDocument.createElement('canvas');
        canvas.className = 'gl';
        this.sizeGl(canvas);
        const renderer = createGlRenderer(canvas);
        if (!renderer) return this.glFailed();
        canvas.addEventListener('webglcontextlost', this.onGlLost);
        canvas.addEventListener('webglcontextrestored', this.onGlRestored);
        this.glCanvas = canvas;
        this.gl = renderer;
        (this.host.nativeElement as HTMLElement).insertBefore(
          canvas,
          this.overlayRef().nativeElement,
        );
      }
    } else {
      this.releaseGl();
    }
    if (variant === 'constellation') this.constellation ??= buildConstellation();
    this.prepareBase(variant);
  }

  /**
   * The GPU dropped the Horizon context (driver reset, GPU switch): stop drawing, ask for it back
   * (`preventDefault`), and fall back to Minimal if it does not come back in time.
   */
  private readonly onGlLost = (e: Event): void => {
    e.preventDefault();
    this.gl = null;
    this.horizonDrawnAt = null;
    if (this.restoreTimer) clearTimeout(this.restoreTimer);
    this.restoreTimer = setTimeout(() => {
      this.restoreTimer = null;
      this.glFailed();
    }, GL_RESTORE_TIMEOUT_MS);
  };

  /** The context is back: everything on it is gone, so build the renderer again. */
  private readonly onGlRestored = (): void => {
    if (this.restoreTimer) clearTimeout(this.restoreTimer);
    this.restoreTimer = null;
    const canvas = this.glCanvas;
    if (!canvas) return;
    const renderer = createGlRenderer(canvas);
    if (!renderer) return this.glFailed();
    this.gl = renderer;
    this.frameCost.reset();
    this.invalidate();
  };

  private releaseGl(): void {
    if (this.restoreTimer) clearTimeout(this.restoreTimer);
    this.restoreTimer = null;
    // Unhooked first: `dispose` loses the context on purpose, which must not look like a crash.
    this.glCanvas?.removeEventListener('webglcontextlost', this.onGlLost);
    this.glCanvas?.removeEventListener('webglcontextrestored', this.onGlRestored);
    this.gl?.dispose();
    this.gl = null;
    this.horizonDrawnAt = null;
    if (this.glCanvas) {
      this.glCanvas.width = 0;
      this.glCanvas.height = 0;
      this.glCanvas.remove();
      this.glCanvas = null;
    }
  }

  /**
   * The base canvas holds what does not move: the Constellation starfield (rendered once by the
   * shader into a throwaway WebGL canvas, copied, and the context released), else plain colour.
   */
  private prepareBase(variant: BackgroundVariant): void {
    const ctx = this.base;
    if (!ctx) return;
    const canvas = ctx.canvas;
    // Intensity dims the starfield through the canvas opacity (over the near-black host), so a
    // slider drag never renders the shader again.
    canvas.style.opacity = String(Math.min(1, this.appearance.intensity() * INTENSITY_GAIN));
    const key = `${variant}|${this.width}x${this.height}`;
    if (key === this.baseKey) return;
    if (variant !== 'constellation') {
      canvas.width = 1;
      canvas.height = 1;
      ctx.fillStyle = BACKDROP_COLOR;
      ctx.fillRect(0, 0, 1, 1);
      this.baseKey = key;
      return;
    }
    const scratch = this.host.nativeElement.ownerDocument.createElement('canvas');
    this.sizeGl(scratch);
    const renderer = createGlRenderer(scratch, { preserve: true });
    if (!renderer) return this.glFailed();
    // Full brightness; the canvas opacity dims it.
    renderer.draw('cosmos', {
      time: 0,
      intensity: 1 / INTENSITY_GAIN,
      pointer: 0,
      px: 0.5,
      py: 0.5,
    });
    canvas.width = scratch.width;
    canvas.height = scratch.height;
    ctx.drawImage(scratch, 0, 0);
    renderer.dispose();
    scratch.width = 0;
    scratch.height = 0;
    this.baseKey = key;
  }

  /**
   * WebGL is unavailable, software-only, too slow or lost for good: Minimal from now on, and a
   * one-time notice when anything can draw.
   */
  private glFailed(): void {
    this.releaseGl();
    if (!this.glAvailable()) return;
    this.glAvailable.set(false);
    if (!this.overlay) return;
    try {
      if (localStorage.getItem(NO_GL_NOTICE_KEY)) return;
      localStorage.setItem(NO_GL_NOTICE_KEY, '1');
    } catch {
      // Not remembered: the notice may show again next time.
    }
    this.toasts.show(this.i18n.t('toast.backdropNoGpu'));
  }

  private invalidate(): void {
    this.dirty = true;
    this.schedule();
  }

  private schedule(): void {
    if (this.raf || !this.ready) return;
    this.raf = requestAnimationFrame(this.tick);
  }

  private readonly tick = (now: number): void => {
    this.raf = 0;
    const live = this.policy.shouldAnimate(now, {
      active: this.windowState.active(),
      reducedMotion: this.reducedMotion(),
      motion: this.appearance.motion(),
    });
    // The GPU's cost of the last Horizon frame shows up as the wait for this callback.
    const drawnAt = this.horizonDrawnAt;
    this.horizonDrawnAt = null;
    if (drawnAt !== null && live && this.frameCost.record(now - drawnAt)) {
      this.glFailed();
      return;
    }
    if (!live && !this.dirty) {
      this.frameCost.reset();
      return;
    }
    if (live && !this.dirty && !this.policy.frameDue(now, this.lastDraw)) {
      this.schedule();
      return;
    }
    const dt = Math.min((now - this.lastTick) / 1000, MAX_FRAME_DT_S);
    this.lastTick = now;
    if (live) {
      this.time += Math.max(0, dt);
      const p = this.pointer;
      if (this.mouse) {
        p.x += (this.mouse.x - p.x) * POINTER_FOLLOW;
        p.y += (this.mouse.y - p.y) * POINTER_FOLLOW;
        p.a += (1 - p.a) * POINTER_FADE_IN;
      } else {
        p.a += (0 - p.a) * POINTER_FADE_OUT;
      }
    }
    const drewHorizon = this.draw();
    this.dirty = false;
    this.lastDraw = now;
    if (live) {
      this.schedule();
      if (drewHorizon) this.horizonDrawnAt = performance.now();
    }
  };

  /** Draws one frame; true when it was a Horizon frame on the GPU. */
  private draw(): boolean {
    const variant = this.variant();
    const intensity = this.appearance.intensity();
    const ctx = this.overlay;
    if (variant === 'horizon') {
      if (ctx) ctx.clearRect(0, 0, ctx.canvas.width, ctx.canvas.height);
      // No renderer while the context is lost: nothing to draw until it is restored.
      if (!this.gl) return false;
      const p = this.pointer;
      this.gl.draw('horizon', {
        time: this.time,
        intensity,
        pointer: p.a,
        px: p.x / SCENE_W,
        py: p.y / SCENE_H,
      });
      return true;
    }
    if (!ctx) return false;
    const w = ctx.canvas.width;
    const h = ctx.canvas.height;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, w, h);
    if (variant === 'none') return false;
    const { scale, dx, dy } = coverTransform(w, h);
    ctx.setTransform(scale, 0, 0, scale, dx, dy);
    if (variant === 'minimal') drawMinimal(ctx, this.time, intensity, this.pointer);
    else if (this.constellation)
      drawConstellation(ctx, this.constellation, this.time, intensity, this.pointer);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    return false;
  }
}

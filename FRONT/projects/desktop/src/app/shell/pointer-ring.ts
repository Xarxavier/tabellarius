import { ChangeDetectionStrategy, Component, DestroyRef, ElementRef, inject } from '@angular/core';

/** Ring diameter (px) while the mouse moves. */
const RING_SIZE = 28;
/** Ring diameter (px) while a mouse button is down (the ring "presses"). */
const RING_SIZE_DOWN = 22;
/** Above every overlay, dialog and toast (just under the 32-bit maximum, leaving headroom). */
const RING_Z_INDEX = 2_147_483_000;

/**
 * Highlight ring that follows the mouse pointer, drawn above everything (never intercepts
 * clicks). Only for a mouse (not touch or pen); hidden when the pointer leaves the window.
 * Positioned with a transform outside Angular change detection, one update per frame.
 */
@Component({
  selector: 'tab-pointer-ring',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { 'aria-hidden': 'true' },
  template: '',
  styles: `
    :host {
      position: fixed;
      left: 0;
      top: 0;
      z-index: ${RING_Z_INDEX};
      width: ${RING_SIZE}px;
      height: ${RING_SIZE}px;
      margin: ${-RING_SIZE / 2}px 0 0 ${-RING_SIZE / 2}px;
      border-radius: 50%;
      pointer-events: none;
      border: 1.5px solid color-mix(in srgb, var(--scope-accent, var(--hud-accent-1)) 70%, #fff);
      box-shadow:
        0 0 10px color-mix(in srgb, var(--scope-accent, var(--hud-accent-1)) 45%, transparent),
        inset 0 0 6px color-mix(in srgb, var(--scope-accent, var(--hud-accent-1)) 25%, transparent);
      opacity: 0;
      transition:
        opacity 0.15s,
        width 0.12s,
        height 0.12s,
        margin 0.12s;
      will-change: transform;
    }
    :host(.on) {
      opacity: 0.85;
    }
    :host(.down) {
      width: ${RING_SIZE_DOWN}px;
      height: ${RING_SIZE_DOWN}px;
      margin: ${-RING_SIZE_DOWN / 2}px 0 0 ${-RING_SIZE_DOWN / 2}px;
    }
    @media (prefers-reduced-motion: reduce) {
      :host {
        transition: none;
      }
    }
  `,
})
export class PointerRing {
  constructor() {
    const el = inject(ElementRef<HTMLElement>).nativeElement as HTMLElement;
    const view = el.ownerDocument.defaultView;
    let raf = 0;
    let x = 0;
    let y = 0;
    const place = () => {
      raf = 0;
      el.style.transform = `translate3d(${x}px, ${y}px, 0)`;
    };
    const onMove = (e: PointerEvent) => {
      if (e.pointerType !== 'mouse') {
        el.classList.remove('on');
        return;
      }
      x = e.clientX;
      y = e.clientY;
      el.classList.add('on');
      if (!raf) raf = requestAnimationFrame(place);
    };
    const onDown = (e: PointerEvent) => {
      if (e.pointerType === 'mouse') el.classList.add('down');
    };
    const onUp = () => el.classList.remove('down');
    const onLeave = () => el.classList.remove('on', 'down');
    const opts: AddEventListenerOptions = { passive: true, capture: true };
    view?.addEventListener('pointermove', onMove, opts);
    view?.addEventListener('pointerdown', onDown, opts);
    view?.addEventListener('pointerup', onUp, opts);
    view?.addEventListener('blur', onLeave);
    el.ownerDocument.documentElement.addEventListener('pointerleave', onLeave);
    inject(DestroyRef).onDestroy(() => {
      view?.removeEventListener('pointermove', onMove, opts);
      view?.removeEventListener('pointerdown', onDown, opts);
      view?.removeEventListener('pointerup', onUp, opts);
      view?.removeEventListener('blur', onLeave);
      el.ownerDocument.documentElement.removeEventListener('pointerleave', onLeave);
      if (raf) cancelAnimationFrame(raf);
    });
  }
}

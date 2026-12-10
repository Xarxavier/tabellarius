import {
  ChangeDetectionStrategy,
  Component,
  DestroyRef,
  effect,
  ElementRef,
  inject,
  input,
  signal,
} from '@angular/core';

import { outlinePath, panelPath, relativeBox, tabVisible } from './outline';

/** The sidebar's current item (the folder tree marks it with `aria-current`). */
const CURRENT_TAB = '[aria-current="page"]';

/**
 * One accent outline that joins the active sidebar tab to the content panel (see `outlinePath`).
 * Redrawn on the next frame whenever either element resizes, the sidebar scrolls, or the
 * current tab changes; drawn in the current scope's accent (`--scope-accent`).
 */
@Component({
  selector: 'tab-scope-outline',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { 'aria-hidden': 'true' },
  template: `<svg><path [attr.d]="path()" /></svg>`,
  styles: `
    :host {
      position: absolute;
      inset: 0;
      z-index: 3;
      pointer-events: none;
    }
    svg {
      position: absolute;
      inset: 0;
      width: 100%;
      height: 100%;
      overflow: visible;
    }
    path {
      fill: none;
      stroke: var(--scope-accent);
      stroke-width: 1.5;
      stroke-linejoin: round;
      filter: drop-shadow(0 0 6px color-mix(in srgb, var(--scope-accent) 45%, transparent));
      transition: stroke 0.2s;
    }
  `,
})
export class ScopeOutline {
  /** The sidebar (scrolling container of the tabs). */
  readonly side = input<HTMLElement | null>(null);
  /** The content panel. */
  readonly panel = input.required<HTMLElement>();

  protected readonly path = signal('');
  private readonly host = inject(ElementRef<HTMLElement>);
  private raf = 0;

  constructor() {
    const destroyRef = inject(DestroyRef);
    const redraw = () => this.schedule();
    effect((onCleanup) => {
      const side = this.side();
      const panel = this.panel();
      this.schedule();
      const resize = typeof ResizeObserver === 'function' ? new ResizeObserver(redraw) : null;
      resize?.observe(panel);
      const mutations =
        typeof MutationObserver === 'function' ? new MutationObserver(redraw) : null;
      if (side) {
        resize?.observe(side);
        mutations?.observe(side, {
          subtree: true,
          childList: true,
          attributes: true,
          attributeFilter: ['aria-current', 'class'],
        });
        side.addEventListener('scroll', redraw, { capture: true, passive: true });
      }
      onCleanup(() => {
        resize?.disconnect();
        mutations?.disconnect();
        side?.removeEventListener('scroll', redraw, { capture: true });
      });
    });
    destroyRef.onDestroy(() => {
      if (this.raf) cancelAnimationFrame(this.raf);
    });
  }

  private schedule(): void {
    if (this.raf) return;
    this.raf = requestAnimationFrame(() => {
      this.raf = 0;
      this.measure();
    });
  }

  private measure(): void {
    const origin = (this.host.nativeElement as HTMLElement).getBoundingClientRect();
    const panel = relativeBox(this.panel().getBoundingClientRect(), origin);
    if (panel.r - panel.l < 1) {
      this.path.set('');
      return;
    }
    const side = this.side();
    const tabEl = side?.querySelector<HTMLElement>(CURRENT_TAB);
    if (!side || !tabEl) {
      // Nothing current (settings, calendar): no outline.
      this.path.set('');
      return;
    }
    const viewport = relativeBox(side.getBoundingClientRect(), origin);
    const raw = relativeBox(tabEl.getBoundingClientRect(), origin);
    if (!tabVisible(raw, viewport)) {
      this.path.set(panelPath(panel));
      return;
    }
    const tab = { ...raw, t: Math.max(raw.t, viewport.t), b: Math.min(raw.b, viewport.b) };
    this.path.set(outlinePath(tab, panel));
  }
}

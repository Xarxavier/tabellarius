import { afterNextRender, DestroyRef, Directive, ElementRef, inject, signal } from '@angular/core';

import { inTauri } from '../desktop-bridge';

/** Hover state of the maximize caption button as Windows sees it (`window://caption-state`). */
export type CaptionState = 'normal' | 'hover' | 'pressed';

/**
 * Windows 11 Snap Layouts on the custom title bar: reports the maximize button's rectangle (CSS
 * px, client coordinates) to the Rust side, which answers WM_NCHITTEST with HTMAXBUTTON there so
 * Windows shows the snap flyout, and handles the click itself. Hover/pressed come back as an
 * event because the webview no longer receives mouse input over that rectangle.
 * Contract: `window_caption_layout({ maximize: { x, y, width, height } | null })`.
 */
@Directive({
  selector: '[tabSnapMaximize]',
  host: {
    '[class.is-hover]': 'state() === "hover"',
    '[class.is-pressed]': 'state() === "pressed"',
  },
})
export class SnapMaximize {
  private readonly host = inject(ElementRef<HTMLElement>);
  protected readonly state = signal<CaptionState>('normal');

  constructor() {
    if (!inTauri()) return;
    const destroyRef = inject(DestroyRef);
    let unlisten: (() => void) | null = null;
    let frame = 0;
    const report = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => void this.report());
    };
    afterNextRender(() => {
      report();
      const observer = new ResizeObserver(report);
      observer.observe(this.host.nativeElement);
      observer.observe(document.documentElement);
      window.addEventListener('resize', report);
      // devicePixelRatio changes (moving to another monitor, scaling) re-report the rectangle.
      let dpr = matchMedia(`(resolution: ${devicePixelRatio}dppx)`);
      const onDpr = () => {
        dpr.removeEventListener('change', onDpr);
        dpr = matchMedia(`(resolution: ${devicePixelRatio}dppx)`);
        dpr.addEventListener('change', onDpr);
        report();
      };
      dpr.addEventListener('change', onDpr);
      void import('@tauri-apps/api/event').then(async ({ listen }) => {
        const stop = await listen<{ maximize: CaptionState }>('window://caption-state', (e) =>
          this.state.set(e.payload.maximize),
        );
        if (destroyRef.destroyed) stop();
        else unlisten = stop;
      });
      destroyRef.onDestroy(() => {
        observer.disconnect();
        window.removeEventListener('resize', report);
        dpr.removeEventListener('change', onDpr);
        cancelAnimationFrame(frame);
        unlisten?.();
        void this.send(null);
      });
    });
  }

  private async report(): Promise<void> {
    const r = this.host.nativeElement.getBoundingClientRect();
    const visible = r.width > 0 && r.height > 0;
    await this.send(visible ? { x: r.left, y: r.top, width: r.width, height: r.height } : null);
  }

  private async send(maximize: { x: number; y: number; width: number; height: number } | null): Promise<void> {
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('window_caption_layout', { maximize });
    } catch {
      // Not on Windows or the command is unavailable: the button keeps working as a plain button.
    }
  }
}

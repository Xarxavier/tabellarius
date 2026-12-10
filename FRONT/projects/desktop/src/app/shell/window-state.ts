import { computed, DestroyRef, inject, Injectable, Signal, signal } from '@angular/core';
import { DOCUMENT } from '@angular/common';

import { inTauri } from '../desktop-bridge';

/**
 * The desktop window as the shell needs it: maximized (Restore caption button, square corners)
 * and active (shown, not minimized and focused), so animations run only while someone can see
 * them. Replaced by a fake in tests.
 */
@Injectable({ providedIn: 'root', useFactory: () => new TauriWindowState() })
export abstract class WindowState {
  abstract readonly maximized: Signal<boolean>;
  /** The window is visible, not minimized and has the focus. */
  abstract readonly active: Signal<boolean>;
}

/**
 * Reads the document (visibility, focus) everywhere, and the Tauri window (maximized,
 * minimized, focus) on load and after every resize or focus change; outside Tauri it is never
 * maximized.
 */
export class TauriWindowState extends WindowState {
  private readonly current = signal(false);
  private readonly minimized = signal(false);
  private readonly focused = signal(true);
  private readonly visible = signal(true);
  readonly maximized = this.current.asReadonly();
  readonly active = computed(() => this.visible() && this.focused() && !this.minimized());

  constructor() {
    super();
    const doc = inject(DOCUMENT);
    const destroyRef = inject(DestroyRef);
    const view = doc.defaultView;
    const onVisibility = () => this.visible.set(doc.visibilityState !== 'hidden');
    const onFocus = () => this.focused.set(true);
    const onBlur = () => this.focused.set(false);
    onVisibility();
    doc.addEventListener('visibilitychange', onVisibility);
    view?.addEventListener('focus', onFocus);
    view?.addEventListener('blur', onBlur);
    destroyRef.onDestroy(() => {
      doc.removeEventListener('visibilitychange', onVisibility);
      view?.removeEventListener('focus', onFocus);
      view?.removeEventListener('blur', onBlur);
    });

    if (!inTauri()) return;
    const unlisten: (() => void)[] = [];
    void import('@tauri-apps/api/window')
      .then(async ({ getCurrentWindow }) => {
        const win = getCurrentWindow();
        const refresh = async () => {
          const [maximized, minimized] = await Promise.all([win.isMaximized(), win.isMinimized()]);
          this.current.set(maximized);
          this.minimized.set(minimized);
        };
        await refresh();
        this.focused.set(await win.isFocused());
        const stops = await Promise.all([
          win.onResized(() => void refresh().catch(() => undefined)),
          win.onFocusChanged(({ payload }) => this.focused.set(payload)),
        ]);
        if (destroyRef.destroyed) stops.forEach((stop) => stop());
        else unlisten.push(...stops);
      })
      .catch(() => {
        // Window API unavailable: keep the normal (not maximized, active) shell.
      });
    destroyRef.onDestroy(() => unlisten.forEach((stop) => stop()));
  }
}

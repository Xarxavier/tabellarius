import { DestroyRef, inject, Injectable, Signal, signal } from '@angular/core';

import { inTauri } from '../desktop-bridge';

/**
 * Whether the desktop window is maximized, so the shell can show the Restore caption button and
 * drop its rounded corners. Replaced by a fake in tests.
 */
@Injectable({ providedIn: 'root', useFactory: () => new TauriWindowState() })
export abstract class WindowState {
  abstract readonly maximized: Signal<boolean>;
}

/** Reads the Tauri window on load and after every resize; outside Tauri it is never maximized. */
export class TauriWindowState extends WindowState {
  private readonly current = signal(false);
  readonly maximized = this.current.asReadonly();

  constructor() {
    super();
    if (!inTauri()) return;
    const destroyRef = inject(DestroyRef);
    let unlisten: (() => void) | null = null;
    void import('@tauri-apps/api/window')
      .then(async ({ getCurrentWindow }) => {
        const win = getCurrentWindow();
        const refresh = async () => this.current.set(await win.isMaximized());
        await refresh();
        const stop = await win.onResized(() => void refresh().catch(() => undefined));
        if (destroyRef.destroyed) stop();
        else unlisten = stop;
      })
      .catch(() => {
        // Window API unavailable: keep the normal (not maximized) shell.
      });
    destroyRef.onDestroy(() => unlisten?.());
  }
}

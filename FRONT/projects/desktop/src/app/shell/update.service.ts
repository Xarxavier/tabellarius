import { computed, DestroyRef, inject, Injectable, signal } from '@angular/core';

import { TauriBridge, Unlisten } from '../tauri-bridge';

/** Mirrors `update::Phase` (Rust). */
export type UpdatePhase =
  | { readonly state: 'idle' }
  | { readonly state: 'downloading'; readonly received: number; readonly total: number }
  | { readonly state: 'installing' }
  | { readonly state: 'restarting' }
  | { readonly state: 'failed'; readonly code: string; readonly message: string };

/** Mirrors `update::UpdateStatus` (Rust). */
export interface UpdateStatus {
  /** This build checks for updates (an update address is compiled in; not a Store install). */
  readonly enabled: boolean;
  readonly current: string;
  /** The newer published version, if any. */
  readonly available: string | null;
  /** The user chose "Later" for this version. */
  readonly dismissed: boolean;
  /** "Update now" can replace this copy (it was installed with the installer). */
  readonly canInstall: boolean;
  /** Several checks in a row (about a day) could not reach the update server. */
  readonly checkFailing: boolean;
  readonly phase: UpdatePhase;
}

/** What the banner is about. */
export type UpdateNotice = 'available' | 'rollbackFailed' | 'signatureRefused' | 'checkFailing';

/** An interrupted update could not be undone: shown even without a newer version. */
export const ROLLBACK_FAILED = 'tabUpdateRollbackFailed';
/** The published manifest's signature is missing or does not verify: nothing is offered. */
export const SIGNATURE_CODES: readonly string[] = [
  'tabUpdateSignatureMissing',
  'tabUpdateSignatureInvalid',
];

export const UPDATE_STATUS_EVENT = 'update://status';
/** The Windows notification was clicked: bring the banner into view. */
export const UPDATE_FOCUS_EVENT = 'update://focus';

/**
 * The app-update state from the Rust side (`update_status`, `update://status`), and the banner's
 * two actions. Outside the desktop app there is never an update to show.
 */
@Injectable({ providedIn: 'root' })
export class UpdateService {
  private readonly bridge = inject(TauriBridge);

  readonly status = signal<UpdateStatus | null>(null);
  /** Bumped each time the notification is clicked. */
  readonly focusRequests = signal(0);
  /** Shown again after "Later" when the user clicked the notification (for that version). */
  private readonly forced = signal(false);
  /** "Can't check for updates" / "Update refused" hidden for this session. */
  private readonly checkHintHidden = signal(false);

  readonly busy = computed(() => {
    const state = this.status()?.phase.state;
    return state === 'downloading' || state === 'installing' || state === 'restarting';
  });

  /** What the banner shows, or `null` when it is hidden. */
  readonly notice = computed<UpdateNotice | null>(() => {
    const s = this.status();
    if (!s || !s.enabled) return null;
    if (s.phase.state === 'failed' && s.phase.code === ROLLBACK_FAILED) return 'rollbackFailed';
    if (s.phase.state === 'failed' && SIGNATURE_CODES.includes(s.phase.code)) {
      return this.checkHintHidden() ? null : 'signatureRefused';
    }
    if (s.available) return !s.dismissed || this.forced() || this.busy() ? 'available' : null;
    return s.checkFailing && !this.checkHintHidden() ? 'checkFailing' : null;
  });

  readonly visible = computed(() => this.notice() !== null);

  constructor() {
    const unlisten: Unlisten[] = [];
    let destroyed = false;
    inject(DestroyRef).onDestroy(() => {
      destroyed = true;
      unlisten.forEach((u) => u());
    });
    const keep = (u: Unlisten) => (destroyed ? u() : unlisten.push(u));
    void this.bridge
      .listen<UpdateStatus>(UPDATE_STATUS_EVENT, (status) => this.apply(status))
      .then(keep, () => undefined);
    void this.bridge
      .listen<void>(UPDATE_FOCUS_EVENT, () => {
        this.forced.set(true);
        this.focusRequests.update((n) => n + 1);
      })
      .then(keep, () => undefined);
    void this.bridge.invoke<UpdateStatus>('update_status').then(
      (status) => {
        if (status && !this.status()) this.apply(status);
      },
      () => undefined,
    );
  }

  /** A notification click brings back only the version it was about. */
  private apply(status: UpdateStatus): void {
    if (status.available !== this.status()?.available) this.forced.set(false);
    this.status.set(status);
  }

  /** "Update now". Progress, errors and the restart arrive as status events. */
  async install(): Promise<void> {
    try {
      await this.bridge.invoke('update_install');
    } catch (error) {
      // The status event normally reports the failure; keep the banner honest if it did not.
      const current = this.status();
      if (current && current.phase.state !== 'failed') {
        const code = (error as { code?: string } | null)?.code ?? 'tabUpdateInstallFailed';
        this.status.set({ ...current, phase: { state: 'failed', code, message: '' } });
      }
    }
  }

  /** "Later": hides the banner for this version (a newer one shows it again). */
  async later(): Promise<void> {
    const version = this.status()?.available;
    if (!version) {
      this.checkHintHidden.set(true);
      return;
    }
    this.forced.set(false);
    try {
      this.apply(await this.bridge.invoke<UpdateStatus>('update_dismiss', { version }));
    } catch {
      const current = this.status();
      if (current) this.status.set({ ...current, dismissed: true });
    }
  }
}

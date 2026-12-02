import { Injectable } from '@angular/core';

/** Mirrors `stats::StatsInfo` (Rust). */
export interface StatsInfo {
  /** This build has a statistics endpoint compiled in. */
  readonly available: boolean;
  readonly enabled: boolean;
  /** The user has chosen (settings switch or first-run prompt). */
  readonly asked: boolean;
  /** Exactly what is sent, worded for people. */
  readonly fields: readonly string[];
}

/** True inside the Tauri webview (false in a plain browser, e.g. `ng serve`). */
export function inTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

/** Calls into the Rust side of the Tauri app. Replaced in tests. */
@Injectable({ providedIn: 'root' })
export class DesktopBridge {
  readonly available = inTauri();

  async minimize(): Promise<void> {
    if (!this.available) return;
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    await getCurrentWindow().minimize();
  }

  async toggleMaximize(): Promise<void> {
    if (!this.available) return;
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    await getCurrentWindow().toggleMaximize();
  }

  async close(): Promise<void> {
    if (!this.available) return;
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    await getCurrentWindow().close();
  }

  /** Usage statistics state from the Rust side (`null` outside the desktop app). */
  async statsInfo(): Promise<StatsInfo | null> {
    if (!this.available) return null;
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke<StatsInfo>('stats_info');
  }

  /** Turns usage statistics on or off; applied immediately by the Rust side. */
  async setStatsEnabled(enabled: boolean): Promise<StatsInfo | null> {
    if (!this.available) return null;
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke<StatsInfo>('stats_set_enabled', { enabled });
  }

  /** The privacy policy URL compiled into this build (`null` when it has none or outside the app). */
  async privacyPolicyUrl(): Promise<string | null> {
    if (!this.available) return null;
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke<string | null>('privacy_policy_url');
  }

  /** Opens the compiled-in privacy policy in the default browser (the UI cannot choose the URL). */
  async openPrivacyPolicy(): Promise<void> {
    if (!this.available) return;
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke('open_privacy_policy');
  }

  /** Starts the system-browser sign-in (stubbed on the Rust side for now). */
  async signIn(): Promise<void> {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke('sign_in');
  }
}

import { Injectable } from '@angular/core';

import { inTauri } from './desktop-bridge';

/** Stops listening to an event. */
export type Unlisten = () => void;

/** How a Tauri command rejects: a stable code and a message worded for people. */
export interface CommandError {
  readonly code: string;
  readonly message: string;
}

/** The message to show for a rejected command (or any other error). */
export function errorMessage(error: unknown): string {
  if (
    error &&
    typeof error === 'object' &&
    'message' in error &&
    typeof error.message === 'string'
  ) {
    return error.message;
  }
  return typeof error === 'string' && error ? error : 'Something went wrong';
}

/**
 * What read-only commands answer outside the desktop app (plain browser, `ng serve`): no
 * accounts, no mail, no events. Every other command rejects.
 */
const OFFLINE_ANSWERS: Readonly<Record<string, () => unknown>> = {
  mail_capabilities: () => ({
    microsoftAvailable: false,
    windowsAccountsAvailable: false,
    presets: [],
  }),
  mail_windows_accounts: () => [],
  mail_accounts: () => [],
  mail_messages: () => [],
  mail_sync: () => ({ added: 0 }),
  calendar_load: () => ({ calendars: [], events: [] }),
};

const DESKTOP_ONLY: CommandError = {
  code: 'tabDesktopOnly',
  message: 'This works in the desktop app',
};

/**
 * Generic access to the Rust side: commands (`invoke`) and events (`listen`). The mail and
 * calendar stores go through this so tests can replace it with a fake.
 */
@Injectable({ providedIn: 'root' })
export class TauriBridge {
  readonly available = inTauri();

  async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
    if (!this.available) {
      const answer = OFFLINE_ANSWERS[command];
      if (answer) return answer() as T;
      throw DESKTOP_ONLY;
    }
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke<T>(command, args);
  }

  /** A command whose argument is raw bytes (no JSON), with string headers. */
  async invokeBytes<T>(
    command: string,
    bytes: Uint8Array,
    headers: Record<string, string>,
  ): Promise<T> {
    if (!this.available) throw DESKTOP_ONLY;
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke<T>(command, bytes, { headers });
  }

  async listen<T>(event: string, handler: (payload: T) => void): Promise<Unlisten> {
    if (!this.available) return () => undefined;
    const { listen } = await import('@tauri-apps/api/event');
    return listen<T>(event, (e) => handler(e.payload));
  }
}

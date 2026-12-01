import { InjectionToken, Signal } from '@angular/core';

import { Account, FolderId, Message } from './models';

/** Reverts the change it was returned for. Calling it twice has no further effect. */
export type Undo = () => void;

export interface MoveResult {
  readonly undo: Undo;
  /** Messages removed for good (deleting from Trash). */
  readonly deletedPermanently: number;
}

/** What the compose window produces. */
export interface Draft {
  /** Set when editing an existing draft. */
  readonly draftId?: string;
  readonly accountId: string;
  readonly to: string;
  readonly cc: string;
  readonly subject: string;
  readonly text: string;
}

export type SyncStage = 'connecting' | 'headers' | 'scanning' | 'done';

export interface AccountSyncProgress {
  readonly accountId: string;
  /** 0..1 */
  readonly fraction: number;
  readonly stage: SyncStage;
  readonly fetched: number;
  readonly total: number;
}

export interface SyncResult {
  readonly added: number;
}

/**
 * Mailbox port. The in-memory implementation backs the UI today; an implementation over the
 * local IMAP/Microsoft sync engine (through Tauri commands) replaces it without UI changes.
 * All mutations are immediate in the UI and return an undo.
 */
export abstract class MailStore {
  abstract readonly accounts: Signal<readonly Account[]>;
  /** Every message already delivered to the client, in any folder. */
  abstract readonly messages: Signal<readonly Message[]>;

  abstract markRead(ids: readonly string[], read: boolean): Undo;
  /** Returns the new flag state. */
  abstract toggleFlag(id: string): boolean;
  /** Moving to Trash what is already in Trash deletes it permanently. */
  abstract move(ids: readonly string[], target: FolderId): MoveResult;
  abstract setTrusted(id: string, trusted: boolean): Undo;
  abstract saveDraft(draft: Draft): Message;
  abstract discardDraft(id: string): Undo;
  /** Sends (removing the draft it came from, if any). */
  abstract send(draft: Draft): Undo;
  abstract sync(
    onProgress: (progress: readonly AccountSyncProgress[]) => void,
  ): Promise<SyncResult>;
}

/** Duration of one (simulated) sync, in ms. 0 completes immediately (tests). */
export const SYNC_DURATION_MS = new InjectionToken<number>('SYNC_DURATION_MS', {
  providedIn: 'root',
  factory: () =>
    typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches
      ? 700
      : 3000,
});

/** "Now" for date grouping. Replaced in tests. */
export const CLOCK = new InjectionToken<() => Date>('CLOCK', {
  providedIn: 'root',
  factory: () => () => new Date(),
});

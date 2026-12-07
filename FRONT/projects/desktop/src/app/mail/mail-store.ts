import { InjectionToken, Signal, signal } from '@angular/core';

import {
  Account,
  Attachment,
  Folder,
  FolderKey,
  Message,
  readOnlyReason,
  TrustedSender,
} from './models';
import {
  EMPTY_SIGNATURES,
  Signature,
  SignatureDefaults,
  SignatureInput,
  SignatureSet,
  withDefaults,
  withoutSignature,
  withSaved,
} from './signatures/signatures';

/** Reverts the change it was returned for. Calling it twice has no further effect. */
export type Undo = () => void;

export interface MoveResult {
  readonly undo: Undo;
  /** Messages removed for good (deleting from Trash). */
  readonly deletedPermanently: number;
}

/** How a message answers another. */
export type ReplyKind = 'reply' | 'replyAll' | 'forward';

/** The message a reply or forward answers (its id), so it is sent in the same thread. */
export interface ReplyRef {
  readonly messageId: string;
  readonly kind: ReplyKind;
}

/** What the compose window produces. */
export interface Draft {
  /** Set when editing an existing draft. */
  readonly draftId?: string;
  readonly accountId: string;
  readonly to: string;
  readonly cc: string;
  readonly bcc?: string;
  readonly subject: string;
  /** The plain-text body (the alternative of `html` when there is one). */
  readonly text: string;
  /**
   * HTML serialized by the composer from its editor model (never pasted HTML); inline images
   * are `data:` URLs. Absent: plain text.
   */
  readonly html?: string;
  /** Staged attachment ids (`stageAttachment`). */
  readonly attachments?: readonly string[];
  /** A reply or forward: the original (kept with the draft). */
  readonly replyTo?: ReplyRef;
}

/** A file attached in the composer, kept by the desktop side until sent or discarded. */
export interface StagedAttachment {
  readonly id: string;
  readonly name: string;
  readonly size: number;
  readonly contentType: string;
}

/** What a saved draft keeps besides its headers and text. */
export interface DraftContent {
  readonly bcc: string;
  readonly html: string | null;
  readonly attachments: readonly StagedAttachment[];
  readonly replyTo?: ReplyRef | null;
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
 * Mailbox port. `TauriMailStore` implements it over the local IMAP/Microsoft sync engine (Tauri
 * commands); tests use an in-memory implementation. All mutations are immediate in the UI and
 * return an undo.
 */
export abstract class MailStore {
  abstract readonly accounts: Signal<readonly Account[]>;
  /** Every message already delivered to the client, in any folder. */
  abstract readonly messages: Signal<readonly Message[]>;

  abstract markRead(ids: readonly string[], read: boolean): Undo;
  /** Returns the new flag state. */
  abstract toggleFlag(id: string): boolean;
  /**
   * Moves to a role folder (each message to its own account's) or to a custom folder (only
   * messages of that folder's account). Moving to Trash what is already in Trash deletes it
   * permanently.
   */
  abstract move(ids: readonly string[], target: FolderKey): MoveResult;
  /** The From addresses the user trusts, per account. */
  abstract readonly trustedSenders: Signal<readonly TrustedSender[]>;
  /**
   * Trusts every message (existing and future) of the account from exactly this address. The
   * engine recomputes the messages' security; the undo stops trusting it.
   */
  abstract trustSender(accountId: string, address: string): Undo;
  /** Stops trusting the address; the undo trusts it again. */
  abstract untrustSender(accountId: string, address: string): Undo;
  abstract saveDraft(draft: Draft): Message;
  abstract discardDraft(id: string): Undo;
  /** Sends (removing the draft it came from, if any). */
  abstract send(draft: Draft): Undo;
  abstract sync(
    onProgress: (progress: readonly AccountSyncProgress[]) => void,
  ): Promise<SyncResult>;

  /** Every folder of every account (role and custom), in account order. */
  readonly folders: Signal<readonly Folder[]> = signal<readonly Folder[]>([]).asReadonly();

  /**
   * Opening a custom folder syncs it (custom folders are not part of the regular sync). Role
   * keys resolve at once.
   */
  openFolder(_key: FolderKey): Promise<void> {
    return Promise.resolve();
  }

  /** False until accounts and messages have been read the first time. */
  readonly loaded: Signal<boolean> = signal(true).asReadonly();

  /** True while the desktop side is still opening the mail store (another copy holds it). */
  readonly starting: Signal<boolean> = signal(false).asReadonly();

  /**
   * Why the desktop side could not open the mail store (a `{ code, message }` error), or `null`.
   * The shell shows it with a "Try again" action (`retryOpen`).
   */
  readonly openError: Signal<unknown> = signal<unknown>(null).asReadonly();

  /** Asks the desktop side to open the mail store again after `openError`. */
  retryOpen(): Promise<void> {
    return Promise.resolve();
  }

  /** Resolves once the first load has finished (successfully or not; not while starting). */
  ready(): Promise<void> {
    return Promise.resolve();
  }

  /** Reads accounts and messages again (after adding or removing an account). */
  reload(): Promise<void> {
    return Promise.resolve();
  }

  /** Fetches the full body of a message whose `bodyLoaded` is false. */
  loadBody(_id: string): Promise<void> {
    return Promise.resolve();
  }

  /**
   * Saves a draft and resolves with its id once stored (the composer's autosave). The draft
   * appears in Drafts; failures reject after telling the user.
   */
  persistDraft(draft: Draft): Promise<string> {
    return Promise.resolve(this.saveDraft(draft).id);
  }

  /** A saved draft's Bcc, HTML and attachments. */
  draftContent(_id: string): Promise<DraftContent> {
    return Promise.resolve({ bcc: '', html: null, attachments: [] });
  }

  /**
   * Keeps a file for the composer (its bytes go to the desktop side, never a path). Rejects with
   * `tabMailAttachmentBlocked` for risky files and `tabMailTooLarge` over the account's limit.
   */
  stageAttachment(_accountId: string, file: File): Promise<StagedAttachment> {
    return Promise.resolve({
      id: `staged-${file.name}`,
      name: file.name,
      size: file.size,
      contentType: file.type,
    });
  }

  /** Stages the attachments of a message being forwarded (blocked ones are left out). */
  stageForwardAttachments(_messageId: string, _accountId: string): Promise<StagedAttachment[]> {
    return Promise.resolve([]);
  }

  // ---- signatures ----------------------------------------------------------------------------

  /** Every signature and the accounts' defaults, as last loaded or changed. */
  protected readonly signatureState = signal<SignatureSet>(EMPTY_SIGNATURES);
  readonly signatures: Signal<SignatureSet> = this.signatureState.asReadonly();
  private signatureSequence = 0;

  /** Reads the signatures (kept in memory here; the desktop store reads them from disk). */
  loadSignatures(): Promise<SignatureSet> {
    return Promise.resolve(this.signatureState());
  }

  /** Creates or updates a signature; resolves with it as stored (sanitized on desktop). */
  saveSignature(input: SignatureInput): Promise<Signature> {
    const saved: Signature = {
      id: input.id ?? `sig${++this.signatureSequence}`,
      accountId: input.accountId,
      name: input.name.trim(),
      html: input.html,
    };
    this.signatureState.update((set) => withSaved(set, saved));
    return Promise.resolve(saved);
  }

  /** Deletes a signature; a default that named it becomes none. */
  deleteSignature(id: string): Promise<void> {
    this.signatureState.update((set) => withoutSignature(set, id));
    return Promise.resolve();
  }

  /** Sets an account's default signatures for new messages and for replies and forwards. */
  setSignatureDefaults(defaults: SignatureDefaults): Promise<void> {
    this.signatureState.update((set) => withDefaults(set, defaults));
    return Promise.resolve();
  }

  /** Saves an attachment to the user's Downloads folder; resolves with the file name used. */
  saveAttachment(_messageId: string, attachment: Attachment): Promise<string> {
    return Promise.resolve(attachment.name);
  }

  /** Why some of these messages can't be changed (read-only account, English), or `null`. */
  readOnlyReason(ids: readonly string[]): string | null {
    return readOnlyReason(this.readOnlyAccount(ids) ?? undefined);
  }

  /** The first read-only account among these messages' accounts, or `null`. */
  readOnlyAccount(ids: readonly string[]): Account | null {
    const set = new Set(ids);
    const accountIds = new Set(
      this.messages()
        .filter((m) => set.has(m.id))
        .map((m) => m.accountId),
    );
    return this.accounts().find((a) => accountIds.has(a.id) && !!readOnlyReason(a)) ?? null;
  }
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

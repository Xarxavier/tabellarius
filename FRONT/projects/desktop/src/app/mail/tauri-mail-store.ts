import { DestroyRef, inject, Injectable, InjectionToken, signal } from '@angular/core';
import { TOAST_LIFETIME_MS, ToastService } from '@tab/ui';

import { I18n, MessageKey } from '../i18n';
import { CommandError, TauriBridge } from '../tauri-bridge';
import {
  AccountDto,
  accountFromDto,
  FolderDto,
  folderFromDto,
  MessageBodyDto,
  MessageDto,
  messageFromDto,
  TrustedSenderDto,
  trustedSenderFromDto,
  withBody,
} from './mail-dto';
import {
  AccountSyncProgress,
  CLOCK,
  Draft,
  DraftContent,
  MailStore,
  MoveResult,
  StagedAttachment,
  SyncResult,
  Undo,
} from './mail-store';
import {
  Signature,
  SignatureDefaults,
  SignatureInput,
  SignatureSet,
  withDefaults,
  withoutSignature,
  withSaved,
} from './signatures/signatures';
import {
  Account,
  Attachment,
  bodyFromText,
  cannotSendReason,
  Folder,
  FolderId,
  FolderKey,
  isRoleFolder,
  Message,
  TrustedSender,
} from './models';

/** The desktop side is still opening the mail store (`mail::codes::STARTING`). */
const MAIL_STARTING = 'tabMailStarting';

/**
 * How long commands that can't be taken back wait before running (deleting from Trash,
 * discarding a draft, sending): the life of the toast that offers "Undo".
 */
export const UNDO_WINDOW_MS = new InjectionToken<number>('UNDO_WINDOW_MS', {
  providedIn: 'root',
  factory: () => TOAST_LIFETIME_MS,
});

/**
 * `mail://changed` events arriving within this window are answered by one reload (a sync emits
 * them in bursts, and each reload reads the whole mailbox). 0 reloads on every event (tests).
 */
export const MAIL_RELOAD_COALESCE_MS = new InjectionToken<number>('MAIL_RELOAD_COALESCE_MS', {
  providedIn: 'root',
  factory: () => 200,
});

/** While the desktop side is still opening the store, the load is retried this often. */
const STARTING_RETRY_MS = 500;
/**
 * Retries stop after this long (the desktop side gives up by itself well before: at most 60 s
 * waiting for another copy, then 60 s opening); the UI then offers to try again.
 */
export const STARTING_GIVE_UP_MS = new InjectionToken<number>('STARTING_GIVE_UP_MS', {
  providedIn: 'root',
  factory: () => 150_000,
});

/** The desktop side could not open the store (`mail::codes`); `retryOpen` tries again. */
const OPEN_FAILURES: ReadonlySet<string> = new Set(['tabMailOpenFailed', 'tabMailStoreInUse']);

const msgKey = (id: string) => `msg:${id}`;

const NOTHING: Undo = () => undefined;

/** Runs `fn` the first time only. */
function once(fn: () => void): Undo {
  let done = false;
  return () => {
    if (done) return;
    done = true;
    fn();
  };
}

/**
 * Keeps the full body already fetched when a reload brings the message back with its preview only.
 * The verdict is not kept: when the list item carries one derived from the stored inspection
 * (`inspected`, the DTO's `inspected`) it comes from the same result as the body, so the fresh
 * one wins (a rescan after a detector update, a change of sender trust; including none at all).
 * Without an inspection (`inspected` false: not scanned yet, or a local message whose own text
 * makes `bodyLoaded` true without any inspection) the list says nothing about the verdict, so the
 * known one stays unless sender trust changed.
 */
function keepBody(fresh: Message, known: Message, inspected: boolean): Message {
  const { invite: _invite, ...rest } = fresh;
  return {
    ...rest,
    body: known.body,
    bodyLoaded: true,
    security:
      inspected || fresh.trustedSender !== known.trustedSender ? fresh.security : known.security,
    attachments: known.attachments,
    images: known.images,
    verified: known.verified,
    ...(known.invite ? { invite: known.invite } : {}),
  };
}

/**
 * Mailbox over the desktop sync engine (Tauri commands). Every mutation changes the UI at once,
 * then runs the command; a failed command puts the messages back and says why in a toast.
 * Commands that can't be undone remotely (permanent delete, discard, send) wait for the undo
 * window to pass, and "Undo" cancels them.
 */
@Injectable()
export class TauriMailStore extends MailStore {
  private readonly bridge = inject(TauriBridge);
  private readonly toasts = inject(ToastService);
  private readonly now = inject(CLOCK);
  private readonly undoWindow = inject(UNDO_WINDOW_MS);
  private readonly i18n = inject(I18n);
  private readonly coalesceMs = inject(MAIL_RELOAD_COALESCE_MS);
  private readonly giveUpMs = inject(STARTING_GIVE_UP_MS);

  private readonly accountList = signal<readonly Account[]>([]);
  private readonly all = signal<readonly Message[]>([]);
  private readonly isLoaded = signal(false);
  private readonly isStarting = signal(false);
  private readonly trustedList = signal<readonly TrustedSender[]>([]);
  private readonly folderList = signal<readonly Folder[]>([]);
  private readonly openFailure = signal<unknown>(null);

  readonly accounts = this.accountList.asReadonly();
  override readonly folders = this.folderList.asReadonly();
  readonly trustedSenders = this.trustedList.asReadonly();
  readonly messages = this.all.asReadonly();
  override readonly loaded = this.isLoaded.asReadonly();
  override readonly starting = this.isStarting.asReadonly();
  override readonly openError = this.openFailure.asReadonly();

  /** Removed in the UI while a deferred command waits or runs. */
  private readonly hidden = new Set<string>();
  /** Shown in the UI until the command that creates them answers (sent copies, new drafts). */
  private readonly local = new Map<string, Message>();
  /** Changes whose command is still running, re-applied over reloads. */
  private readonly inFlight = new Map<string, (m: Message) => Message>();
  private readonly bodyRequests = new Set<string>();
  private readonly firstLoad: Promise<void>;
  private firstLoadDone: () => void = () => undefined;
  private localSequence = 0;
  /** Reloads started so far, and the newest one (see `reload`). */
  private reloads = 0;
  private latestReload: Promise<void> = Promise.resolve();
  /** A coalesced reload waiting to run (see `MAIL_RELOAD_COALESCE_MS`). */
  private changedTimer: ReturnType<typeof setTimeout> | null = null;
  /** The next load while the desktop side is still opening the store. */
  private startingTimer: ReturnType<typeof setTimeout> | null = null;
  /** When the current wait for the store began (`null`: not waiting). */
  private startingSince: number | null = null;
  private destroyed = false;
  /** The last write command per resource (`msg:<id>`, …), so writes run in the order made. */
  private readonly writes = new Map<string, Promise<unknown>>();

  constructor() {
    super();
    this.firstLoad = new Promise((resolve) => (this.firstLoadDone = resolve));
    void this.reload();
    const unlisten = this.bridge.listen('mail://changed', () => this.changed());
    inject(DestroyRef).onDestroy(() => {
      this.destroyed = true;
      if (this.changedTimer) clearTimeout(this.changedTimer);
      if (this.startingTimer) clearTimeout(this.startingTimer);
      void unlisten.then((stop) => stop());
    });
  }

  /**
   * The store is still opening: keeps "starting" and retries the load (`mail://changed` normally
   * follows; retrying too covers an event sent before this window was listening). False once
   * the wait has lasted `STARTING_GIVE_UP_MS`.
   */
  private keepWaiting(): boolean {
    const now = Date.now();
    this.startingSince ??= now;
    if (now - this.startingSince >= this.giveUpMs) return false;
    this.isStarting.set(true);
    if (!this.destroyed && !this.startingTimer) {
      this.startingTimer = setTimeout(() => {
        this.startingTimer = null;
        if (this.isStarting()) void this.reload();
      }, STARTING_RETRY_MS);
    }
    return true;
  }

  private stopWaiting(): void {
    this.startingSince = null;
    this.isStarting.set(false);
    if (this.startingTimer) clearTimeout(this.startingTimer);
    this.startingTimer = null;
  }

  /** The desktop side could not open the store: asks it to try again, then waits as at start. */
  override async retryOpen(): Promise<void> {
    this.openFailure.set(null);
    this.isStarting.set(true);
    try {
      await this.bridge.invoke('mail_retry_open');
    } catch (error) {
      this.isStarting.set(false);
      this.openFailure.set(error);
      return;
    }
    await this.reload();
  }

  /**
   * Runs `command` after every earlier write on any of `keys` has settled, so two writes to the
   * same message, draft or signature reach the desktop side in the order they were made (its
   * commands run concurrently). Runs at once when nothing is pending on them.
   */
  private queued<T>(keys: readonly string[], command: () => Promise<T>): Promise<T> {
    const pending = keys.map((k) => this.writes.get(k)).filter((p): p is Promise<unknown> => !!p);
    const run = pending.length ? Promise.all(pending).then(command) : command();
    const tail = run.catch(() => undefined);
    for (const key of keys) this.writes.set(key, tail);
    void tail.then(() => {
      for (const key of keys) if (this.writes.get(key) === tail) this.writes.delete(key);
    });
    return run;
  }

  private write<T = unknown>(
    keys: readonly string[],
    command: string,
    args?: Record<string, unknown>,
  ): Promise<T> {
    return this.queued(keys, () => this.bridge.invoke<T>(command, args));
  }

  /** `mail://changed`: one reload per burst, at most `coalesceMs` after the first event. */
  private changed(): void {
    if (this.coalesceMs <= 0) {
      void this.reload();
      return;
    }
    if (this.changedTimer) return;
    this.changedTimer = setTimeout(() => {
      this.changedTimer = null;
      void this.reload();
    }, this.coalesceMs);
  }

  override ready(): Promise<void> {
    return this.firstLoad;
  }

  /**
   * Background syncs ask for reloads often and their answers may come back out of order: only
   * the newest one is applied, and an older caller waits for it.
   */
  override reload(): Promise<void> {
    const run = this.load(++this.reloads);
    this.latestReload = run;
    return run;
  }

  private async load(sequence: number): Promise<void> {
    try {
      const [accounts, messages, trusted, folders] = await Promise.all([
        this.bridge.invoke<AccountDto[]>('mail_accounts'),
        this.bridge.invoke<MessageDto[]>('mail_messages'),
        this.bridge.invoke<TrustedSenderDto[] | undefined>('mail_trusted_senders'),
        this.bridge.invoke<FolderDto[] | undefined>('mail_folders'),
      ]);
      if (sequence !== this.reloads) return this.latestReload;
      this.accountList.set(accounts.map(accountFromDto));
      this.replaceAll(messages);
      this.trustedList.set((trusted ?? []).map(trustedSenderFromDto));
      this.folderList.set((folders ?? []).map(folderFromDto));
      this.stopWaiting();
      this.openFailure.set(null);
    } catch (error) {
      if (sequence !== this.reloads) return this.latestReload;
      const code = (error as Partial<CommandError> | null)?.code;
      // Still opening the store: not loaded yet; `mail://changed` follows once it is open.
      if (code === MAIL_STARTING && this.keepWaiting()) return;
      this.stopWaiting();
      if (code === MAIL_STARTING || (code && OPEN_FAILURES.has(code))) {
        // Shown with a "Try again" action (`openError`), not as a toast.
        this.openFailure.set(error);
      } else {
        this.toasts.show(this.i18n.t('mail.toast.readFailed', { error: this.i18n.error(error) }));
      }
    }
    this.isLoaded.set(true);
    this.firstLoadDone();
  }

  /** New list from the desktop side, keeping what the UI knows better for now. */
  private replaceAll(fresh: readonly MessageDto[]): void {
    const known = new Map(this.all().map((m) => [m.id, m]));
    const merged = fresh
      .filter((dto) => !this.hidden.has(dto.id))
      .map((dto) => {
        const m = messageFromDto(dto);
        const before = known.get(m.id);
        const withKnownBody =
          before?.bodyLoaded !== false && m.bodyLoaded === false && before
            ? keepBody(m, before, dto.inspected ?? dto.bodyLoaded)
            : m;
        return this.inFlight.get(m.id)?.(withKnownBody) ?? withKnownBody;
      });
    const present = new Set(merged.map((m) => m.id));
    this.all.set([...merged, ...[...this.local.values()].filter((m) => !present.has(m.id))]);
  }

  private byId(id: string): Message | undefined {
    return this.all().find((m) => m.id === id);
  }

  private update(ids: readonly string[], change: (m: Message) => Message): void {
    const set = new Set(ids);
    this.all.update((list) => list.map((m) => (set.has(m.id) ? change(m) : m)));
  }

  /** Remembers the given messages as they are now; the result puts them back (re-adding removed ones). */
  private snapshot(ids: readonly string[]): () => void {
    const wanted = new Set(ids);
    const saved = this.all().filter((m) => wanted.has(m.id));
    return () => {
      const byId = new Map(saved.map((m) => [m.id, m]));
      this.all.update((list) => {
        const kept = list.map((m) => byId.get(m.id) ?? m);
        const present = new Set(list.map((m) => m.id));
        return [...kept, ...saved.filter((m) => !present.has(m.id))];
      });
    };
  }

  /** Optimistic change + command; reverts and explains on failure. Returns the local revert. */
  private mutate(
    ids: readonly string[],
    change: (m: Message) => Message,
    command: () => Promise<unknown>,
    failure: MessageKey,
  ): () => void {
    const restore = this.snapshot(ids);
    for (const id of ids) this.inFlight.set(id, change);
    this.update(ids, change);
    const settle = () => {
      for (const id of ids) if (this.inFlight.get(id) === change) this.inFlight.delete(id);
    };
    command().then(settle, (error) => {
      settle();
      restore();
      this.toasts.show(this.failureText(failure, error));
    });
    return restore;
  }

  /** Runs a follow-up command (an undo); on failure says so and reloads the truth. */
  private follow(command: string, args: Record<string, unknown>, failure: MessageKey): void {
    const ids = (args['ids'] as readonly string[] | undefined) ?? [];
    this.write(ids.map(msgKey), command, args).catch((error) => {
      this.toasts.show(this.failureText(failure, error));
      void this.reload();
    });
  }

  /**
   * Removes messages from the UI now and runs `command` when the undo window has passed. The
   * returned undo cancels it while it hasn't started.
   */
  private deferRemoval(
    ids: readonly string[],
    command: () => Promise<unknown>,
    failure: MessageKey,
  ): Undo {
    const restore = this.snapshot(ids);
    const set = new Set(ids);
    for (const id of ids) this.hidden.add(id);
    this.all.update((list) => list.filter((m) => !set.has(m.id)));
    const unhide = () => ids.forEach((id) => this.hidden.delete(id));
    let waiting = true;
    const timer = setTimeout(() => {
      waiting = false;
      command().then(unhide, (error) => {
        unhide();
        restore();
        this.toasts.show(this.failureText(failure, error));
      });
    }, this.undoWindow);
    return () => {
      if (!waiting) return;
      waiting = false;
      clearTimeout(timer);
      unhide();
      restore();
    };
  }

  /** "Couldn’t move: <reason>" in the active language, worded when the failure happens. */
  private failureText(failure: MessageKey, error: unknown): string {
    return this.i18n.t('mail.toast.failed', {
      failure: this.i18n.t(failure),
      error: this.i18n.error(error),
    });
  }

  /** Draft as sent over the bridge: ids of drafts not saved yet are not real ids. */
  private wire(draft: Draft): Draft {
    const { draftId, ...rest } = draft;
    return draftId && !this.local.has(draftId) ? { draftId, ...rest } : rest;
  }

  private nextLocalId(kind: string): string {
    return `local-${kind}-${++this.localSequence}`;
  }

  markRead(ids: readonly string[], read: boolean): Undo {
    if (this.readOnlyReason(ids)) return NOTHING;
    const set = new Set(ids);
    const changed = this.all()
      .filter((m) => set.has(m.id) && m.unread === read)
      .map((m) => m.id);
    if (!changed.length) return NOTHING;
    const restore = this.mutate(
      changed,
      (m) => ({ ...m, unread: !read }),
      () => this.write(changed.map(msgKey), 'mail_mark_read', { ids: changed, read }),
      read ? 'mail.failure.markRead' : 'mail.failure.markUnread',
    );
    return once(() => {
      restore();
      this.follow('mail_mark_read', { ids: changed, read: !read }, 'mail.failure.undo');
    });
  }

  toggleFlag(id: string): boolean {
    const message = this.byId(id);
    if (!message || this.readOnlyReason([id])) return message?.flagged ?? false;
    const flagged = !message.flagged;
    this.mutate(
      [id],
      (m) => ({ ...m, flagged }),
      () => this.write([msgKey(id)], 'mail_set_flag', { id, flagged }),
      'mail.failure.flag',
    );
    return flagged;
  }

  /** Syncs a custom folder (only done when it is opened); the engine's change event reloads. */
  override async openFolder(key: FolderKey): Promise<void> {
    if (isRoleFolder(key)) return;
    try {
      await this.bridge.invoke('mail_sync_folder', { key });
    } catch (error) {
      this.toasts.show(
        this.i18n.t('mail.toast.folderSyncFailed', { error: this.i18n.error(error) }),
      );
    }
  }

  move(ids: readonly string[], target: FolderKey): MoveResult {
    if (this.readOnlyReason(ids)) return { undo: NOTHING, deletedPermanently: 0 };
    const set = new Set(ids);
    const selected = this.all().filter((m) => set.has(m.id));
    const purge =
      target === 'trash' ? selected.filter((m) => m.folder === 'trash').map((m) => m.id) : [];
    const moving = selected.filter((m) => m.folder !== target);
    let undoMove = NOTHING;
    if (moving.length) {
      const movingIds = moving.map((m) => m.id);
      const from = new Map<FolderKey, string[]>();
      for (const m of moving) {
        const list = from.get(m.folder);
        if (list) list.push(m.id);
        else from.set(m.folder, [m.id]);
      }
      const restore = this.mutate(
        movingIds,
        (m) => ({ ...m, folder: target }),
        () => this.write(movingIds.map(msgKey), 'mail_move', { ids: movingIds, target }),
        'mail.failure.move',
      );
      undoMove = () => {
        restore();
        for (const [folder, back] of from)
          this.follow('mail_move', { ids: back, target: folder }, 'mail.failure.undoMove');
      };
    }
    const undoPurge = purge.length
      ? this.deferRemoval(
          purge,
          () => this.write(purge.map(msgKey), 'mail_delete_permanently', { ids: purge }),
          'mail.failure.delete',
        )
      : NOTHING;
    return {
      undo: once(() => {
        undoMove();
        undoPurge();
      }),
      deletedPermanently: purge.length,
    };
  }

  trustSender(accountId: string, address: string): Undo {
    return this.changeTrust('mail_trust_sender', 'mail_untrust_sender', accountId, address);
  }

  untrustSender(accountId: string, address: string): Undo {
    // The list shows the change at once; a failure puts the entry back.
    const before = this.trustedList();
    this.trustedList.update((list) =>
      list.filter((t) => !(t.accountId === accountId && t.address === address)),
    );
    return this.changeTrust('mail_untrust_sender', 'mail_trust_sender', accountId, address, () =>
      this.trustedList.set(before),
    );
  }

  /**
   * Runs a trust command, then reloads: the engine recomputes every message from that address.
   * The undo runs the opposite command once the first one has settled.
   */
  private changeTrust(
    command: string,
    opposite: string,
    accountId: string,
    address: string,
    revert?: () => void,
  ): Undo {
    const args = { accountId, address };
    const keys = [`trust:${accountId}:${address.trim().toLowerCase()}`];
    const done = this.write(keys, command, args).then(
      () => this.reload(),
      (error) => {
        revert?.();
        this.toasts.show(this.failureText('mail.failure.trust', error));
      },
    );
    return once(() => {
      void done.then(() =>
        this.write(keys, opposite, args).then(
          () => this.reload(),
          (error) => {
            this.toasts.show(this.failureText('mail.failure.undo', error));
            void this.reload();
          },
        ),
      );
    });
  }

  private ownMessage(draft: Draft, folder: FolderId, id: string): Message {
    const account = this.accounts().find((a) => a.id === draft.accountId);
    return {
      id,
      accountId: draft.accountId,
      folder,
      date: this.now(),
      from: { name: 'You', email: account?.email ?? '' },
      to: draft.to || (folder === 'drafts' ? '(no recipient)' : ''),
      cc: draft.cc,
      subject: draft.subject || '(no subject)',
      body: bodyFromText(draft.text),
      bodyLoaded: true,
      ...(folder === 'drafts' ? { draftText: draft.text } : {}),
      unread: false,
      flagged: false,
      verified: false,
      needsReply: false,
      attachments: [],
      images: [],
      security: null,
      trustedSender: false,
    };
  }

  /** Puts the answer of a command in place of the local message it was standing in for. */
  private settleLocal(localId: string, dto: MessageDto, alsoRemove?: string): void {
    this.local.delete(localId);
    const real = messageFromDto(dto);
    this.all.update((list) => [
      ...list.filter((m) => m.id !== localId && m.id !== real.id && m.id !== alsoRemove),
      real,
    ]);
  }

  saveDraft(draft: Draft): Message {
    const existing = draft.draftId ? this.byId(draft.draftId) : undefined;
    const id = existing?.id ?? this.nextLocalId('draft');
    const optimistic = {
      ...this.ownMessage(draft, 'drafts', id),
      ...(existing ? { date: this.now() } : {}),
    };
    const restore = existing
      ? this.snapshot([id])
      : () => this.all.update((list) => list.filter((m) => m.id !== id));
    if (existing) {
      this.all.update((list) => list.map((m) => (m.id === id ? optimistic : m)));
    } else {
      this.local.set(id, optimistic);
      this.all.update((list) => [...list, optimistic]);
    }
    this.write<MessageDto>([msgKey(id)], 'mail_save_draft', { draft: this.wire(draft) }).then(
      (dto) => this.settleLocal(id, dto),
      (error) => {
        this.local.delete(id);
        restore();
        this.toasts.show(this.failureText('mail.failure.saveDraft', error));
      },
    );
    return optimistic;
  }

  override async persistDraft(draft: Draft): Promise<string> {
    try {
      const wire = this.wire(draft);
      const dto = await this.write<MessageDto>(
        wire.draftId ? [msgKey(wire.draftId)] : [],
        'mail_save_draft',
        { draft: wire },
      );
      const saved = messageFromDto(dto);
      this.all.update((list) => [...list.filter((m) => m.id !== saved.id), saved]);
      return saved.id;
    } catch (error) {
      this.toasts.show(this.failureText('mail.failure.saveDraft', error));
      throw error;
    }
  }

  override draftContent(id: string): Promise<DraftContent> {
    return this.write<DraftContent>([msgKey(id)], 'mail_draft', { id });
  }

  override async loadSignatures(): Promise<SignatureSet> {
    const set = await this.bridge.invoke<SignatureSet>('mail_signatures');
    this.signatureState.set(set);
    return set;
  }

  override async saveSignature(input: SignatureInput): Promise<Signature> {
    const saved = await this.write<Signature>(
      input.id ? [`signature:${input.id}`] : [],
      'mail_save_signature',
      { signature: input },
    );
    this.signatureState.update((set) => withSaved(set, saved));
    return saved;
  }

  override async deleteSignature(id: string): Promise<void> {
    await this.write([`signature:${id}`], 'mail_delete_signature', { id });
    this.signatureState.update((set) => withoutSignature(set, id));
  }

  override async setSignatureDefaults(defaults: SignatureDefaults): Promise<void> {
    await this.write([`signature-defaults:${defaults.accountId}`], 'mail_set_signature_defaults', {
      defaults,
    });
    this.signatureState.update((set) => withDefaults(set, defaults));
  }

  override async stageAttachment(accountId: string, file: File): Promise<StagedAttachment> {
    const bytes = new Uint8Array(await file.arrayBuffer());
    return this.bridge.invokeBytes<StagedAttachment>('mail_stage_attachment', bytes, {
      'x-account-id': encodeURIComponent(accountId),
      'x-file-name': encodeURIComponent(file.name),
      'x-content-type': encodeURIComponent(file.type || 'application/octet-stream'),
    });
  }

  override stageForwardAttachments(
    messageId: string,
    accountId: string,
  ): Promise<StagedAttachment[]> {
    return this.bridge.invoke<StagedAttachment[]>('mail_stage_forward_attachments', {
      messageId,
      accountId,
    });
  }

  discardDraft(id: string): Undo {
    if (this.local.has(id)) {
      // Not saved on the desktop side yet: removing it locally is enough.
      const saved = this.local.get(id)!;
      this.local.delete(id);
      this.all.update((list) => list.filter((m) => m.id !== id));
      return once(() => {
        this.local.set(id, saved);
        this.all.update((list) => [...list, saved]);
      });
    }
    return this.deferRemoval(
      [id],
      () => this.write([msgKey(id)], 'mail_discard_draft', { id }),
      'mail.failure.discardDraft',
    );
  }

  send(draft: Draft): Undo {
    const account = this.accounts().find((a) => a.id === draft.accountId);
    if (!account || cannotSendReason(account)) return NOTHING;
    const sentId = this.nextLocalId('sent');
    const placeholder = this.ownMessage(draft, 'sent', sentId);
    const draftId = draft.draftId;
    const savedDraft = draftId ? this.byId(draftId) : undefined;
    const wire = this.wire(draft);
    if (draftId) this.hidden.add(draftId);
    this.local.set(sentId, placeholder);
    this.all.update((list) => [...list.filter((m) => m.id !== draftId), placeholder]);

    const takeBack = () => {
      this.local.delete(sentId);
      if (draftId) this.hidden.delete(draftId);
      this.all.update((list) => {
        const without = list.filter((m) => m.id !== sentId);
        return savedDraft && !without.some((m) => m.id === savedDraft.id)
          ? [...without, savedDraft]
          : without;
      });
    };
    let waiting = true;
    const timer = setTimeout(() => {
      waiting = false;
      this.write<MessageDto | null>(draftId ? [msgKey(draftId)] : [], 'mail_send', {
        draft: wire,
      }).then(
        (dto) => {
          if (draftId) this.hidden.delete(draftId);
          if (dto) {
            this.settleLocal(sentId, dto, draftId);
            return;
          }
          // Sent, but the local store could not keep the copy: never offered for sending again.
          this.local.delete(sentId);
          this.all.update((list) => list.filter((m) => m.id !== sentId && m.id !== draftId));
          void this.reload();
        },
        (error) => {
          takeBack();
          // Nothing typed is lost: a new message becomes a draft.
          if (!savedDraft) this.saveDraft(wire);
          this.toasts.show(this.i18n.t('mail.toast.notSent', { error: this.i18n.error(error) }));
        },
      );
    }, this.undoWindow);
    return () => {
      if (!waiting) return;
      waiting = false;
      clearTimeout(timer);
      takeBack();
    };
  }

  async sync(onProgress: (progress: readonly AccountSyncProgress[]) => void): Promise<SyncResult> {
    const unlisten = await this.bridge.listen<readonly AccountSyncProgress[]>(
      'mail://sync-progress',
      onProgress,
    );
    try {
      const result = await this.bridge.invoke<SyncResult>('mail_sync');
      await this.reload();
      return result;
    } finally {
      unlisten();
    }
  }

  override async loadBody(id: string): Promise<void> {
    const message = this.byId(id);
    if (!message || message.bodyLoaded !== false || this.bodyRequests.has(id)) return;
    this.bodyRequests.add(id);
    try {
      const dto = await this.bridge.invoke<MessageBodyDto>('mail_message_body', { id });
      this.update([id], (m) => withBody(m, dto));
    } catch (error) {
      this.toasts.show(this.i18n.t('mail.toast.openFailed', { error: this.i18n.error(error) }));
    } finally {
      this.bodyRequests.delete(id);
    }
  }

  override async saveAttachment(messageId: string, attachment: Attachment): Promise<string> {
    const { fileName } = await this.bridge.invoke<{ fileName: string }>('mail_save_attachment', {
      id: messageId,
      index: attachment.index ?? 0,
    });
    return fileName;
  }
}

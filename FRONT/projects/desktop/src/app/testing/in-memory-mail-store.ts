import { computed, inject, Injectable, InjectionToken, signal } from '@angular/core';

import {
  AccountSyncProgress,
  CLOCK,
  Draft,
  DraftContent,
  MailStore,
  MoveResult,
  StagedAttachment,
  SYNC_DURATION_MS,
  SyncResult,
  SyncStage,
  Undo,
} from '../mail/mail-store';
import { createMessage, MOCK_ACCOUNTS, mockFolders, mockMailbox } from './mock-data';
import {
  Account,
  bodyFromText,
  Folder,
  FolderKey,
  isRoleFolder,
  Message,
  TrustedSender,
} from '../mail/models';
import { SecurityAssessment } from '../mail/security';

/** Test stand-in for the engine's address normalization (the real one also punycodes). */
const normalize = (address: string) =>
  address
    .trim()
    .replace(/^<(.*)>$/, '$1')
    .trim()
    .toLowerCase();

/**
 * Test stand-in for the engine's trust rule: risky attachments still drive the verdict, every
 * other finding becomes informational.
 */
function trustedAssessment(security: SecurityAssessment | null): SecurityAssessment | null {
  if (!security) return null;
  const findings = security.findings.map((f) =>
    f.kind === 'riskyAttachment' ? f : { ...f, severity: 'info' as const },
  );
  const risky = findings.some((f) => f.severity !== 'info');
  return { ...security, findings, verdict: risky ? 'suspicious' : 'informational' };
}

/** Extra archived messages generated for the demo (exercises the virtualized list). */
export const MOCK_ARCHIVE_SIZE = new InjectionToken<number>('MOCK_ARCHIVE_SIZE', {
  providedIn: 'root',
  factory: () => 4000,
});

/** Simulated mailbox sizes and how early (0..1 of the sync) each account finishes. */
const SYNC_TOTALS: Record<string, number> = { work: 8950, personal: 1204, other: 312 };
const SYNC_FINISH: Record<string, number> = { work: 1, personal: 0.75, other: 0.45 };
const FRAME_MS = 33;

export function syncProgressAt(account: Account, k: number): AccountSyncProgress {
  const fraction = Math.min(1, k / (SYNC_FINISH[account.id] ?? 1));
  const total = SYNC_TOTALS[account.id] ?? 1000;
  const stage: SyncStage =
    fraction >= 1
      ? 'done'
      : fraction > 0.72
        ? 'scanning'
        : fraction > 0.12
          ? 'headers'
          : 'connecting';
  return {
    accountId: account.id,
    fraction,
    stage,
    fetched: Math.round(Math.min(1, fraction / 0.72) * total),
    total,
  };
}

/** In-memory mailbox with the demo data. Nothing leaves the process. */
@Injectable()
export class InMemoryMailStore extends MailStore {
  private readonly now = inject(CLOCK);
  private readonly syncDuration = inject(SYNC_DURATION_MS);
  private readonly seed = mockMailbox(this.now(), inject(MOCK_ARCHIVE_SIZE));
  private pending = this.seed.pending;
  private readonly pool = [...this.seed.pool];
  private readonly all = signal<readonly Message[]>(this.seed.delivered);
  private readonly trusted = signal<readonly TrustedSender[]>([]);

  readonly accounts = signal<readonly Account[]>(MOCK_ACCOUNTS).asReadonly();
  private readonly folderList = signal<readonly Folder[]>(mockFolders());
  override readonly folders = this.folderList.asReadonly();
  /** Custom folders opened (synced), in order. */
  readonly opened: FolderKey[] = [];
  readonly trustedSenders = this.trusted.asReadonly();
  /** Trust is applied when read, like the engine does: changing it never loses the findings. */
  readonly messages = computed(() => {
    const trusted = new Set(this.trusted().map((t) => `${t.accountId}|${t.address}`));
    return this.all().map((m) =>
      trusted.has(`${m.accountId}|${normalize(m.from.email)}`)
        ? { ...m, trustedSender: true, security: trustedAssessment(m.security) }
        : m,
    );
  });

  private byId(id: string): Message | undefined {
    return this.all().find((m) => m.id === id);
  }

  private update(ids: readonly string[], change: (m: Message) => Message): void {
    const set = new Set(ids);
    this.all.update((list) => list.map((m) => (set.has(m.id) ? change(m) : m)));
  }

  /** Remembers the given messages as they are now; the undo puts them back (re-adding removed ones). */
  private snapshot(ids: readonly string[]): Undo {
    const saved = ids.map((id) => this.byId(id)).filter((m): m is Message => !!m);
    let done = false;
    return () => {
      if (done) return;
      done = true;
      const byId = new Map(saved.map((m) => [m.id, m]));
      this.all.update((list) => {
        const kept = list.map((m) => byId.get(m.id) ?? m);
        const present = new Set(list.map((m) => m.id));
        return [...kept, ...saved.filter((m) => !present.has(m.id))];
      });
    };
  }

  markRead(ids: readonly string[], read: boolean): Undo {
    const undo = this.snapshot(ids);
    this.update(ids, (m) => (m.unread === !read ? m : { ...m, unread: !read }));
    return undo;
  }

  toggleFlag(id: string): boolean {
    this.update([id], (m) => ({ ...m, flagged: !m.flagged }));
    return this.byId(id)?.flagged ?? false;
  }

  override openFolder(key: FolderKey): Promise<void> {
    if (isRoleFolder(key)) return Promise.resolve();
    this.opened.push(key);
    this.folderList.update((list) => list.map((f) => (f.key === key ? { ...f, synced: true } : f)));
    return Promise.resolve();
  }

  move(ids: readonly string[], target: FolderKey): MoveResult {
    const undo = this.snapshot(ids);
    const set = new Set(ids);
    const purge = new Set(
      target === 'trash'
        ? this.all()
            .filter((m) => set.has(m.id) && m.folder === 'trash')
            .map((m) => m.id)
        : [],
    );
    this.all.update((list) =>
      list
        .filter((m) => !purge.has(m.id))
        .map((m) => (set.has(m.id) ? { ...m, folder: target } : m)),
    );
    return { undo, deletedPermanently: purge.size };
  }

  trustSender(accountId: string, address: string): Undo {
    const normalized = normalize(address);
    if (this.trusted().some((t) => t.accountId === accountId && t.address === normalized))
      return () => undefined;
    this.trusted.update((list) => [
      ...list,
      { accountId, address: normalized, addedAt: this.now() },
    ]);
    let done = false;
    return () => {
      if (done) return;
      done = true;
      this.untrustSender(accountId, normalized);
    };
  }

  untrustSender(accountId: string, address: string): Undo {
    const normalized = normalize(address);
    const before = this.trusted();
    if (!before.some((t) => t.accountId === accountId && t.address === normalized))
      return () => undefined;
    this.trusted.set(
      before.filter((t) => !(t.accountId === accountId && t.address === normalized)),
    );
    let done = false;
    return () => {
      if (done) return;
      done = true;
      this.trustSender(accountId, normalized);
    };
  }

  /** Bcc, HTML and attachments of the drafts saved here (what `mail_draft` answers). */
  private readonly draftExtras = new Map<string, DraftContent>();
  private readonly staged = new Map<string, StagedAttachment>();
  private stagedSequence = 0;

  override draftContent(id: string): Promise<DraftContent> {
    return Promise.resolve(this.draftExtras.get(id) ?? { bcc: '', html: null, attachments: [] });
  }

  override stageAttachment(_accountId: string, file: File): Promise<StagedAttachment> {
    const staged = {
      id: `staged${++this.stagedSequence}`,
      name: file.name,
      size: file.size,
      contentType: file.type,
    };
    this.staged.set(staged.id, staged);
    return Promise.resolve(staged);
  }

  override stageForwardAttachments(
    messageId: string,
    _accountId: string,
  ): Promise<StagedAttachment[]> {
    const m = this.byId(messageId);
    const files = (m?.attachments ?? [])
      .filter((a) => !a.blockedReason)
      .map((a) => ({
        id: `staged${++this.stagedSequence}`,
        name: a.name,
        size: 0,
        contentType: 'application/octet-stream',
      }));
    for (const f of files) this.staged.set(f.id, f);
    return Promise.resolve(files);
  }

  saveDraft(draft: Draft): Message {
    const saved = this.saveDraftRow(draft);
    this.draftExtras.set(saved.id, {
      bcc: draft.bcc ?? '',
      html: draft.html ?? null,
      attachments: (draft.attachments ?? []).flatMap((id) => this.staged.get(id) ?? []),
      replyTo: draft.replyTo ?? null,
    });
    return saved;
  }

  private saveDraftRow(draft: Draft): Message {
    const account = this.accounts().find((a) => a.id === draft.accountId) ?? this.accounts()[0]!;
    const fields = {
      accountId: account.id,
      folder: 'drafts' as const,
      date: this.now(),
      from: { name: 'You', email: account.email },
      to: draft.to || '(no recipient)',
      cc: draft.cc,
      subject: draft.subject || '(no subject)',
      body: bodyFromText(draft.text),
      draftText: draft.text,
      unread: false,
    };
    const existing = draft.draftId ? this.byId(draft.draftId) : undefined;
    if (existing) {
      const updated = { ...existing, ...fields };
      this.all.update((list) => list.map((m) => (m.id === existing.id ? updated : m)));
      return updated;
    }
    const created = createMessage(fields);
    this.all.update((list) => [...list, created]);
    return created;
  }

  discardDraft(id: string): Undo {
    const undo = this.snapshot([id]);
    this.all.update((list) => list.filter((m) => m.id !== id));
    return undo;
  }

  send(draft: Draft): Undo {
    const account = this.accounts().find((a) => a.id === draft.accountId) ?? this.accounts()[0]!;
    const restoreDraft = draft.draftId ? this.snapshot([draft.draftId]) : () => undefined;
    const sent = createMessage({
      accountId: account.id,
      folder: 'sent',
      date: this.now(),
      from: { name: 'You', email: account.email },
      to: draft.to,
      cc: draft.cc,
      subject: draft.subject || '(no subject)',
      body: bodyFromText(draft.text),
    });
    this.all.update((list) => [...list.filter((m) => m.id !== draft.draftId), sent]);
    let done = false;
    return () => {
      if (done) return;
      done = true;
      this.all.update((list) => list.filter((m) => m.id !== sent.id));
      restoreDraft();
    };
  }

  async sync(onProgress: (progress: readonly AccountSyncProgress[]) => void): Promise<SyncResult> {
    const accounts = this.accounts();
    const duration = this.syncDuration;
    const started = Date.now();
    for (;;) {
      const k = duration <= 0 ? 1 : Math.min(1, (Date.now() - started) / duration);
      onProgress(accounts.map((a) => syncProgressAt(a, k)));
      if (k >= 1) break;
      await new Promise((resolve) => setTimeout(resolve, FRAME_MS));
    }
    return { added: this.deliver() };
  }

  private deliver(): number {
    if (this.pending.length) {
      const arrived = this.pending;
      this.pending = [];
      this.all.update((list) => [...list, ...arrived]);
      return arrived.length;
    }
    const next = this.pool.shift();
    if (!next) return 0;
    this.all.update((list) => [
      ...list,
      createMessage({ ...next, date: this.now(), unread: true }),
    ]);
    return 1;
  }
}

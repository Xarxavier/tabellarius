import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { setUp } from '../testing';
import { MailActions } from './mail-actions';
import { badgeCount } from './mail-queries';
import { AccountSyncProgress, MailStore } from './mail-store';
import { isFlaggedBySecurity, Message } from './models';

function bySubject(store: MailStore, subject: string): Message {
  const m = store.messages().find((x) => x.subject === subject);
  if (!m) throw new Error(`no message "${subject}"`);
  return m;
}

describe('InMemoryMailStore', () => {
  let store: MailStore;

  beforeEach(() => {
    store = setUp();
  });

  it('counts unread inbox mail per scope and every draft in Drafts', () => {
    const msgs = store.messages();
    expect(badgeCount(msgs, 'all', 'inbox')).toBe(7);
    expect(badgeCount(msgs, 'work', 'inbox')).toBe(3);
    expect(badgeCount(msgs, 'personal', 'inbox')).toBe(4);
    expect(badgeCount(msgs, 'other', 'inbox')).toBe(0);
    expect(badgeCount(msgs, 'all', 'drafts')).toBe(1);
    expect(badgeCount(msgs, 'all', 'spam')).toBe(1);
  });

  it('moves messages and undoes the move', () => {
    const budget = bySubject(store, 'Q1 budget review — final numbers');
    const { undo, deletedPermanently } = store.move([budget.id], 'archive');
    expect(deletedPermanently).toBe(0);
    expect(bySubject(store, budget.subject).folder).toBe('archive');
    expect(badgeCount(store.messages(), 'work', 'inbox')).toBe(2);

    undo();
    expect(bySubject(store, budget.subject).folder).toBe('inbox');
    expect(badgeCount(store.messages(), 'work', 'inbox')).toBe(3);
    undo(); // a second call changes nothing
    expect(bySubject(store, budget.subject).folder).toBe('inbox');
  });

  it('deletes permanently from Trash, and undo brings the message back', () => {
    const legal = bySubject(store, 'Contract draft v4');
    store.move([legal.id], 'trash');
    const total = store.messages().length;
    const result = store.move([legal.id], 'trash');
    expect(result.deletedPermanently).toBe(1);
    expect(store.messages().length).toBe(total - 1);

    result.undo();
    expect(store.messages().length).toBe(total);
    expect(bySubject(store, 'Contract draft v4').folder).toBe('trash');
  });

  it('marks read with undo, and toggles flags', () => {
    const ids = store.messages().filter((m) => m.folder === 'inbox' && m.unread).map((m) => m.id);
    const undo = store.markRead(ids, true);
    expect(badgeCount(store.messages(), 'all', 'inbox')).toBe(0);
    undo();
    expect(badgeCount(store.messages(), 'all', 'inbox')).toBe(7);

    const regatta = bySubject(store, 'Regatta schedule');
    expect(store.toggleFlag(regatta.id)).toBe(false);
    expect(store.toggleFlag(regatta.id)).toBe(true);
  });

  it('saves, updates and discards drafts', () => {
    const draft = store.saveDraft({ accountId: 'work', to: '', cc: '', subject: '', text: 'Hello\nthere' });
    expect(draft.folder).toBe('drafts');
    expect(draft.to).toBe('(no recipient)');
    expect(draft.subject).toBe('(no subject)');
    expect(draft.body).toEqual([
      { inlines: [{ kind: 'text', text: 'Hello' }, { kind: 'lineBreak' }, { kind: 'text', text: 'there' }] },
    ]);

    const updated = store.saveDraft({ draftId: draft.id, accountId: 'work', to: 'a@example.com', cc: '', subject: 'Hi', text: 'x' });
    expect(updated.id).toBe(draft.id);
    expect(store.messages().filter((m) => m.folder === 'drafts')).toHaveLength(2);

    const undo = store.discardDraft(draft.id);
    expect(store.messages().some((m) => m.id === draft.id)).toBe(false);
    undo();
    expect(store.messages().find((m) => m.id === draft.id)?.subject).toBe('Hi');
  });

  it('sends a draft and undo restores the draft', () => {
    const notes = bySubject(store, 'Notes for Thursday review');
    const undo = store.send({ draftId: notes.id, accountId: 'work', to: 'design.lead@example.com', cc: '', subject: notes.subject, text: 'Agenda' });
    expect(store.messages().some((m) => m.id === notes.id)).toBe(false);
    expect(store.messages().filter((m) => m.folder === 'sent' && m.subject === notes.subject)).toHaveLength(1);

    undo();
    expect(store.messages().some((m) => m.id === notes.id)).toBe(true);
    expect(store.messages().filter((m) => m.folder === 'sent' && m.subject === notes.subject)).toHaveLength(0);
  });

  it('trusts a sender (every message from that address, for that account) with undo', () => {
    const bank = bySubject(store, 'Action required: your account is limited');
    expect(isFlaggedBySecurity(bank)).toBe(true);
    const undo = store.trustSender(bank.accountId, ` ${bank.from.email.toUpperCase()} `);
    const trusted = bySubject(store, bank.subject);
    expect(trusted.trustedSender).toBe(true);
    expect(isFlaggedBySecurity(trusted)).toBe(trusted.security?.findings.some((f) => f.kind === 'riskyAttachment') ?? false);
    expect(store.trustedSenders()).toEqual([
      { accountId: bank.accountId, address: bank.from.email.toLowerCase(), addedAt: expect.any(Date) },
    ]);
    // Same address on another account is not trusted.
    expect(store.messages().filter((m) => m.trustedSender).every((m) => m.accountId === bank.accountId)).toBe(true);

    undo();
    expect(bySubject(store, bank.subject).trustedSender).toBe(false);
    expect(isFlaggedBySecurity(bySubject(store, bank.subject))).toBe(true);
    expect(store.trustedSenders()).toEqual([]);
  });

  it('delivers pending mail on the first sync, then one new message per sync', async () => {
    const before = store.messages().length;
    const updates: (readonly AccountSyncProgress[])[] = [];
    const first = await store.sync((p) => updates.push(p));
    expect(first.added).toBe(2);
    expect(store.messages().length).toBe(before + 2);
    expect(updates.at(-1)!.every((p) => p.stage === 'done' && p.fraction === 1)).toBe(true);

    expect((await store.sync(() => undefined)).added).toBe(1);
    expect((await store.sync(() => undefined)).added).toBe(1);
    expect((await store.sync(() => undefined)).added).toBe(0);
  });

  it('generates a large archive for the virtualized list', () => {
    TestBed.resetTestingModule();
    const big = setUp(5000);
    expect(big.messages().filter((m) => m.folder === 'archive').length).toBe(5001);
  });
});

describe('MailActions on trusted senders', () => {
  it('trusts the sender with an Undo toast; undo stops trusting it', () => {
    const store = setUp();
    const actions = TestBed.inject(MailActions);
    const toasts = TestBed.inject(ToastService);
    const bank = bySubject(store, 'Action required: your account is limited');

    actions.trust(bank);
    expect(bySubject(store, bank.subject).trustedSender).toBe(true);
    const toast = toasts.toasts().at(-1)!;
    expect(toast.message).toBe(`You now trust ${bank.from.email}`);
    expect(toast.undo).toBeDefined();

    toasts.undo(toast.id);
    expect(bySubject(store, bank.subject).trustedSender).toBe(false);
    expect(store.trustedSenders()).toEqual([]);
  });

  it('stops trusting with an Undo toast; undo trusts again', () => {
    const store = setUp();
    const actions = TestBed.inject(MailActions);
    const toasts = TestBed.inject(ToastService);
    const bank = bySubject(store, 'Action required: your account is limited');
    store.trustSender(bank.accountId, bank.from.email);

    actions.untrust(bySubject(store, bank.subject));
    expect(bySubject(store, bank.subject).trustedSender).toBe(false);
    const toast = toasts.toasts().at(-1)!;
    expect(toast.message).toBe(`You no longer trust ${bank.from.email}`);
    toasts.undo(toast.id);
    expect(bySubject(store, bank.subject).trustedSender).toBe(true);
  });
});

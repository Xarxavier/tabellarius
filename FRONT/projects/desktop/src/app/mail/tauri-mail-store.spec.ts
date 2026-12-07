import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { TauriBridge } from '../tauri-bridge';
import { TEST_NOW } from '../testing';
import { FakeTauriBridge } from '../testing/fake-tauri-bridge';
import { AccountDto, FolderDto, formatSize, MessageBodyDto, MessageDto } from './mail-dto';
import { MailActions } from './mail-actions';
import { CLOCK, Draft, MailStore, SYNC_DURATION_MS } from './mail-store';
import { Message } from './models';
import { SecurityAssessment } from './security';
import {
  MAIL_RELOAD_COALESCE_MS,
  STARTING_GIVE_UP_MS,
  TauriMailStore,
  UNDO_WINDOW_MS,
} from './tauri-mail-store';

const UNDO_MS = 20;
const settle = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms));

function account(partial: Partial<AccountDto> = {}): AccountDto {
  return {
    id: 'a1',
    label: 'Work',
    email: 'you@example.com',
    kind: 'IMAP',
    color: '#7aa2ff',
    provider: 'imap',
    canModify: true,
    canSend: true,
    status: 'connected',
    statusMessage: null,
    ...partial,
  };
}

function message(partial: Partial<MessageDto> = {}): MessageDto {
  return {
    id: 'm1',
    accountId: 'a1',
    folder: 'inbox',
    date: '2026-11-18T10:00:00Z',
    from: { name: 'Ana', email: 'ana@example.com' },
    to: 'you@example.com',
    cc: '',
    subject: 'Hello',
    preview: 'Short preview',
    bodyLoaded: false,
    unread: true,
    flagged: false,
    verified: true,
    attachments: [
      {
        index: 0,
        name: 'policy.pdf',
        size: 1.2 * 1024 * 1024,
        contentType: 'application/pdf',
        blockedReason: null,
      },
    ],
    images: [],
    security: null,
    invite: null,
    trustedSender: false,
    draftText: null,
    ...partial,
  };
}

const DRAFT: Draft = {
  accountId: 'a1',
  to: 'bo@example.com',
  cc: '',
  subject: 'Plan',
  text: 'See you.',
};

describe('TauriMailStore', () => {
  let bridge: FakeTauriBridge;
  let accounts: AccountDto[];
  let messages: MessageDto[];

  async function setUp(): Promise<MailStore> {
    TestBed.configureTestingModule({
      providers: [
        { provide: TauriBridge, useValue: bridge },
        { provide: MailStore, useClass: TauriMailStore },
        { provide: UNDO_WINDOW_MS, useValue: UNDO_MS },
        { provide: SYNC_DURATION_MS, useValue: 0 },
        { provide: CLOCK, useValue: () => TEST_NOW },
        { provide: MAIL_RELOAD_COALESCE_MS, useValue: 0 },
      ],
    });
    const store = TestBed.inject(MailStore);
    await store.ready();
    return store;
  }

  const toastTexts = () =>
    TestBed.inject(ToastService)
      .toasts()
      .map((t) => t.message);
  const byId = (store: MailStore, id: string): Message | undefined =>
    store.messages().find((m) => m.id === id);

  beforeEach(() => {
    bridge = new FakeTauriBridge();
    accounts = [account()];
    messages = [
      message(),
      message({ id: 'm2', folder: 'trash', subject: 'Old', unread: false, attachments: [] }),
    ];
    bridge.handlers['mail_accounts'] = () => accounts;
    bridge.handlers['mail_messages'] = () => messages;
  });

  afterEach(() => TestBed.inject(ToastService).clear());

  it('waits quietly while the desktop side is still opening the mail store', async () => {
    let opening = true;
    bridge.handlers['mail_accounts'] = () => {
      if (opening) throw { code: 'tabMailStarting', message: 'Still opening' };
      return accounts;
    };
    TestBed.configureTestingModule({
      providers: [
        { provide: TauriBridge, useValue: bridge },
        { provide: MailStore, useClass: TauriMailStore },
        { provide: CLOCK, useValue: () => TEST_NOW },
        { provide: MAIL_RELOAD_COALESCE_MS, useValue: 0 },
      ],
    });
    const store = TestBed.inject(MailStore);
    let ready = false;
    void store.ready().then(() => (ready = true));
    for (let i = 0; i < 10; i++) await Promise.resolve();
    expect(store.starting()).toBe(true);
    expect(store.loaded()).toBe(false);
    expect(ready).toBe(false);
    expect(toastTexts()).toEqual([]);

    // The store is open: the desktop side says so with `mail://changed`.
    opening = false;
    bridge.emit('mail://changed');
    await store.ready();
    expect(store.starting()).toBe(false);
    expect(store.loaded()).toBe(true);
    expect(store.accounts().map((a) => a.email)).toEqual(['you@example.com']);
  });

  it('loads accounts and messages; bodies start as the preview', async () => {
    const store = await setUp();
    expect(store.loaded()).toBe(true);
    expect(store.accounts().map((a) => a.email)).toEqual(['you@example.com']);
    const m1 = byId(store, 'm1')!;
    expect(m1.date.toISOString()).toBe('2026-11-18T10:00:00.000Z');
    expect(m1.bodyLoaded).toBe(false);
    expect(m1.body).toEqual([{ inlines: [{ kind: 'text', text: 'Short preview' }] }]);
    expect(m1.attachments).toEqual([{ index: 0, name: 'policy.pdf', size: '1.2 MB' }]);
  });

  it('reads every folder and syncs a custom folder only when it is opened', async () => {
    const folder = (partial: Partial<FolderDto>): FolderDto => ({
      key: 'inbox',
      accountId: 'a1',
      role: 'inbox',
      name: 'INBOX',
      parentKey: null,
      selectable: true,
      subscribed: true,
      unread: null,
      total: null,
      synced: true,
      ...partial,
    });
    bridge.handlers['mail_folders'] = () => [
      folder({}),
      folder({ key: 'f7', role: null, name: 'Projects', unread: 3, total: 10, synced: false }),
    ];
    messages = [...messages, message({ id: 'm3', folder: 'f7', subject: 'In a folder' })];
    const store = await setUp();
    expect(store.folders().map((f) => [f.key, f.name, f.unread])).toEqual([
      ['inbox', 'INBOX', null],
      ['f7', 'Projects', 3],
    ]);
    expect(byId(store, 'm3')!.folder).toBe('f7');
    await store.openFolder('inbox');
    await store.openFolder('f7');
    expect(bridge.callsOf('mail_sync_folder')).toEqual([{ key: 'f7' }]);

    bridge.fail('mail_sync_folder', 'The server is unreachable');
    await store.openFolder('f7');
    expect(toastTexts().some((t) => t.includes('The server is unreachable'))).toBe(true);
  });

  it('moves to a custom folder by its key', async () => {
    const store = await setUp();
    store.move(['m1'], 'f7');
    expect(byId(store, 'm1')!.folder).toBe('f7');
    expect(bridge.callsOf('mail_move')).toEqual([{ ids: ['m1'], target: 'f7' }]);
  });

  it('formats sizes like the UI always did', () => {
    expect(formatSize(412 * 1024)).toBe('412 KB');
    expect(formatSize(3.4 * 1024 * 1024)).toBe('3.4 MB');
    expect(formatSize(12)).toBe('12 B');
  });

  it('marks read at once and calls the command', async () => {
    const store = await setUp();
    store.markRead(['m1'], true);
    expect(byId(store, 'm1')!.unread).toBe(false);
    expect(bridge.callsOf('mail_mark_read')).toEqual([{ ids: ['m1'], read: true }]);
  });

  it('reverts a failed mark-as-read and says why', async () => {
    const store = await setUp();
    bridge.fail('mail_mark_read', 'The server is unreachable');
    store.markRead(['m1'], true);
    expect(byId(store, 'm1')!.unread).toBe(false);
    await settle();
    expect(byId(store, 'm1')!.unread).toBe(true);
    expect(toastTexts()).toContain('Couldn’t mark as read: The server is unreachable');
  });

  it('moves, and undo moves back', async () => {
    const store = await setUp();
    const { undo, deletedPermanently } = store.move(['m1'], 'archive');
    expect(deletedPermanently).toBe(0);
    expect(byId(store, 'm1')!.folder).toBe('archive');
    expect(bridge.callsOf('mail_move')).toEqual([{ ids: ['m1'], target: 'archive' }]);
    undo();
    undo();
    expect(byId(store, 'm1')!.folder).toBe('inbox');
    // The move back is sent once the move itself has settled (writes keep their order).
    await settle();
    expect(bridge.callsOf('mail_move')).toEqual([
      { ids: ['m1'], target: 'archive' },
      { ids: ['m1'], target: 'inbox' },
    ]);
  });

  it('deletes from Trash only when the undo window has passed', async () => {
    const store = await setUp();
    const { deletedPermanently } = store.move(['m2'], 'trash');
    expect(deletedPermanently).toBe(1);
    expect(byId(store, 'm2')).toBeUndefined();
    expect(bridge.callsOf('mail_delete_permanently')).toEqual([]);
    // A reload while waiting doesn't bring it back.
    bridge.emit('mail://changed');
    await settle();
    expect(byId(store, 'm2')).toBeUndefined();
    await settle(UNDO_MS + 10);
    expect(bridge.callsOf('mail_delete_permanently')).toEqual([{ ids: ['m2'] }]);
  });

  it('undo cancels a permanent delete', async () => {
    const store = await setUp();
    const { undo } = store.move(['m2'], 'trash');
    undo();
    expect(byId(store, 'm2')!.folder).toBe('trash');
    await settle(UNDO_MS + 10);
    expect(bridge.callsOf('mail_delete_permanently')).toEqual([]);
  });

  it('sends when the undo window has passed, replacing the draft with the Sent copy', async () => {
    messages = [
      ...messages,
      message({ id: 'd1', folder: 'drafts', draftText: 'See you.', unread: false }),
    ];
    bridge.handlers['mail_send'] = () =>
      message({ id: 's1', folder: 'sent', subject: 'Plan', unread: false });
    const store = await setUp();
    store.send({ ...DRAFT, draftId: 'd1' });
    expect(byId(store, 'd1')).toBeUndefined();
    expect(store.messages().some((m) => m.folder === 'sent' && m.subject === 'Plan')).toBe(true);
    expect(bridge.callsOf('mail_send')).toEqual([]);
    await settle(UNDO_MS + 10);
    expect(bridge.callsOf('mail_send')).toEqual([{ draft: { ...DRAFT, draftId: 'd1' } }]);
    const sent = store.messages().filter((m) => m.folder === 'sent');
    expect(sent.map((m) => m.id)).toEqual(['s1']);
  });

  it('reads and changes signatures through the desktop commands', async () => {
    const stored = { id: '7', accountId: 'a1', name: 'Work', html: '<p>Ana</p>' };
    bridge.handlers['mail_signatures'] = () => ({
      signatures: [stored],
      defaults: [{ accountId: 'a1', newId: '7', replyId: null }],
    });
    bridge.handlers['mail_save_signature'] = () => ({ ...stored, id: '8', name: 'Short' });
    bridge.handlers['mail_delete_signature'] = () => null;
    bridge.handlers['mail_set_signature_defaults'] = () => null;
    const store = await setUp();
    await store.loadSignatures();
    expect(store.signatures().signatures).toEqual([stored]);

    await store.saveSignature({ accountId: 'a1', name: 'Short', html: '<p>A.</p>' });
    expect(bridge.callsOf('mail_save_signature')).toEqual([
      { signature: { accountId: 'a1', name: 'Short', html: '<p>A.</p>' } },
    ]);
    expect(store.signatures().signatures.map((s) => s.id)).toEqual(['7', '8']);

    await store.setSignatureDefaults({ accountId: 'a1', newId: '8', replyId: '7' });
    expect(bridge.callsOf('mail_set_signature_defaults')).toEqual([
      { defaults: { accountId: 'a1', newId: '8', replyId: '7' } },
    ]);
    await store.deleteSignature('7');
    expect(bridge.callsOf('mail_delete_signature')).toEqual([{ id: '7' }]);
    expect(store.signatures().defaults).toEqual([{ accountId: 'a1', newId: '8', replyId: null }]);
  });

  it('treats a send whose local copy could not be kept as sent', async () => {
    messages = [
      ...messages,
      message({ id: 'd1', folder: 'drafts', draftText: 'See you.', unread: false }),
    ];
    bridge.handlers['mail_send'] = () => null;
    const store = await setUp();
    store.send({ ...DRAFT, draftId: 'd1' });
    await settle(UNDO_MS + 10);
    expect(store.messages().some((m) => m.folder === 'sent')).toBe(false);
    expect(bridge.callsOf('mail_save_draft')).toEqual([]);
    expect(toastTexts().some((t) => t.startsWith('Not sent'))).toBe(false);
  });

  it('undo send cancels it and restores the draft', async () => {
    messages = [
      ...messages,
      message({ id: 'd1', folder: 'drafts', draftText: 'See you.', unread: false }),
    ];
    const store = await setUp();
    const undo = store.send({ ...DRAFT, draftId: 'd1' });
    undo();
    expect(byId(store, 'd1')!.folder).toBe('drafts');
    expect(store.messages().some((m) => m.folder === 'sent')).toBe(false);
    await settle(UNDO_MS + 10);
    expect(bridge.callsOf('mail_send')).toEqual([]);
  });

  it('keeps an unsent new message as a draft when sending fails', async () => {
    bridge.fail('mail_send', 'Authentication failed');
    bridge.handlers['mail_save_draft'] = () =>
      message({ id: 'd9', folder: 'drafts', draftText: 'See you.', unread: false });
    const store = await setUp();
    store.send(DRAFT);
    await settle(UNDO_MS + 10);
    expect(store.messages().some((m) => m.folder === 'sent')).toBe(false);
    expect(bridge.callsOf('mail_save_draft')).toEqual([{ draft: DRAFT }]);
    expect(toastTexts()).toContain('Not sent: Authentication failed. It’s in Drafts.');
  });

  it('refuses changes on read-only accounts, with a clear toast from the actions', async () => {
    accounts = [account({ canModify: false })];
    const store = await setUp();
    store.markRead(['m1'], true);
    store.move(['m1'], 'archive');
    store.toggleFlag('m1');
    expect(byId(store, 'm1')).toMatchObject({ unread: true, folder: 'inbox', flagged: false });
    expect(
      bridge.calls
        .map((c) => c.command)
        .filter(
          (c) =>
            !['mail_accounts', 'mail_messages', 'mail_trusted_senders', 'mail_folders'].includes(c),
        ),
    ).toEqual([]);

    TestBed.inject(MailActions).archive(['m1']);
    expect(toastTexts()).toEqual([
      'you@example.com is connected read-only: messages can’t be changed from Tabellarius',
    ]);
  });

  it('won’t send from an account that can’t send', async () => {
    accounts = [account({ canSend: false })];
    const store = await setUp();
    store.send(DRAFT);
    await settle(UNDO_MS + 10);
    expect(bridge.callsOf('mail_send')).toEqual([]);
    expect(store.messages().some((m) => m.folder === 'sent')).toBe(false);
  });

  it('forwards sync progress events and stops listening afterwards', async () => {
    const progress = [
      { accountId: 'a1', fraction: 0.5, stage: 'headers' as const, fetched: 10, total: 20 },
    ];
    bridge.handlers['mail_sync'] = async () => {
      bridge.emit('mail://sync-progress', progress);
      return { added: 3 };
    };
    const store = await setUp();
    const seen: unknown[] = [];
    const result = await store.sync((p) => seen.push(p));
    expect(result).toEqual({ added: 3 });
    expect(seen).toEqual([progress]);
    expect(bridge.listenerCount('mail://sync-progress')).toBe(0);
  });

  it('loads the full body once, and keeps it over reloads', async () => {
    const body: MessageBodyDto = {
      body: [
        {
          inlines: [
            { kind: 'text', text: 'Full text' },
            { kind: 'blockedLink', text: 'example.com/x' },
          ],
        },
      ],
      security: null,
      attachments: [
        {
          index: 0,
          name: 'a.exe',
          size: 2048,
          contentType: 'application/octet-stream',
          blockedReason: 'Blocked · program',
        },
      ],
      images: [{ source: 'img.example.com' }],
      invite: null,
      verified: false,
      trustedSender: false,
    };
    bridge.handlers['mail_message_body'] = () => body;
    const store = await setUp();
    await Promise.all([store.loadBody('m1'), store.loadBody('m1')]);
    expect(bridge.callsOf('mail_message_body')).toEqual([{ id: 'm1' }]);
    const m1 = byId(store, 'm1')!;
    expect(m1.bodyLoaded).toBe(true);
    expect(m1.body).toEqual(body.body);
    expect(m1.attachments).toEqual([
      { index: 0, name: 'a.exe', size: '2 KB', blockedReason: 'Blocked · program' },
    ]);
    expect(m1.verified).toBe(false);

    bridge.emit('mail://changed');
    await settle();
    expect(byId(store, 'm1')!.body).toEqual(body.body);
  });

  it('reloads when the desktop side says mail changed', async () => {
    const store = await setUp();
    messages = [message({ id: 'm3', subject: 'New' })];
    bridge.emit('mail://changed');
    await settle();
    expect(store.messages().map((m) => m.id)).toEqual(['m3']);
  });

  it('shows mail a background sync brought in, without any user action', async () => {
    const store = await setUp();
    expect(bridge.callsOf('mail_sync')).toEqual([]);
    messages = [...messages, message({ id: 'm9', subject: 'Arrived by itself' })];
    bridge.emit('mail://changed');
    await settle();
    expect(byId(store, 'm9')?.subject).toBe('Arrived by itself');
    expect(bridge.callsOf('mail_sync')).toEqual([]);
  });

  it('answers a burst of change events with one reload', async () => {
    TestBed.configureTestingModule({
      providers: [
        { provide: TauriBridge, useValue: bridge },
        { provide: MailStore, useClass: TauriMailStore },
        { provide: CLOCK, useValue: () => TEST_NOW },
        { provide: MAIL_RELOAD_COALESCE_MS, useValue: 20 },
      ],
    });
    const store = TestBed.inject(MailStore);
    await store.ready();
    const before = bridge.callsOf('mail_messages').length;
    messages = [message({ id: 'm5', subject: 'Burst' })];
    for (let i = 0; i < 5; i++) bridge.emit('mail://changed');
    await settle(40);
    expect(bridge.callsOf('mail_messages').length).toBe(before + 1);
    expect(store.messages().map((m) => m.id)).toEqual(['m5']);
  });

  it('keeps the newest list when background reloads answer out of order', async () => {
    const store = await setUp();
    const answers: ((list: MessageDto[]) => void)[] = [];
    bridge.handlers['mail_messages'] = () =>
      new Promise<MessageDto[]>((resolve) => answers.push(resolve));
    bridge.emit('mail://changed');
    bridge.emit('mail://changed');
    await settle();
    expect(answers.length).toBe(2);
    answers[1]!([message({ id: 'm4', subject: 'Newest' })]);
    await settle();
    answers[0]!([message({ id: 'm3', subject: 'Older' })]);
    await settle();
    expect(store.messages().map((m) => m.id)).toEqual(['m4']);
  });

  it('saves attachments through the desktop side', async () => {
    bridge.handlers['mail_save_attachment'] = () => ({ fileName: 'policy (1).pdf' });
    const store = await setUp();
    const name = await store.saveAttachment('m1', byId(store, 'm1')!.attachments[0]!);
    expect(name).toBe('policy (1).pdf');
    expect(bridge.callsOf('mail_save_attachment')).toEqual([{ id: 'm1', index: 0 }]);
  });
  it('autosaves drafts and resolves with the stored id, without duplicates', async () => {
    let n = 0;
    bridge.handlers['mail_save_draft'] = () =>
      message({
        id: 'd5',
        folder: 'drafts',
        subject: `Plan ${++n}`,
        draftText: 'x',
        unread: false,
      });
    const store = await setUp();
    const rich: Draft = {
      ...DRAFT,
      bcc: 'boss@example.net',
      html: '<p>See <b>you</b>.</p>',
      attachments: ['7'],
    };
    expect(await store.persistDraft(rich)).toBe('d5');
    expect(await store.persistDraft({ ...rich, draftId: 'd5' })).toBe('d5');
    expect(bridge.callsOf('mail_save_draft')).toEqual([
      { draft: rich },
      { draft: { ...rich, draftId: 'd5' } },
    ]);
    expect(
      store
        .messages()
        .filter((m) => m.id === 'd5')
        .map((m) => m.subject),
    ).toEqual(['Plan 2']);
  });

  it('reads a draft’s content and stages files as raw bytes with encoded headers', async () => {
    bridge.handlers['mail_draft'] = () => ({
      bcc: 'b@example.net',
      html: '<p>x</p>',
      attachments: [],
    });
    bridge.handlers['mail_stage_attachment'] = () => ({
      id: '3',
      name: 'año.pdf',
      size: 3,
      contentType: 'application/pdf',
    });
    bridge.handlers['mail_stage_forward_attachments'] = () => [];
    const store = await setUp();
    expect(await store.draftContent('d1')).toEqual({
      bcc: 'b@example.net',
      html: '<p>x</p>',
      attachments: [],
    });
    const staged = await store.stageAttachment(
      'a1',
      new File(['abc'], 'año.pdf', { type: 'application/pdf' }),
    );
    expect(staged.id).toBe('3');
    const [call] = bridge.callsOf('mail_stage_attachment') as {
      bytes: Uint8Array;
      headers: Record<string, string>;
    }[];
    expect(Array.from(call.bytes)).toEqual([97, 98, 99]);
    expect(call.headers).toEqual({
      'x-account-id': 'a1',
      'x-file-name': 'a%C3%B1o.pdf',
      'x-content-type': 'application%2Fpdf',
    });
    await store.stageForwardAttachments('m1', 'a1');
    expect(bridge.callsOf('mail_stage_forward_attachments')).toEqual([
      { messageId: 'm1', accountId: 'a1' },
    ]);
  });

  describe('trusted senders', () => {
    const trusted = [
      { accountId: 'a1', address: 'ana@example.com', addedAt: '2026-11-18T10:00:00Z' },
    ];

    it('loads the list with the mailbox', async () => {
      bridge.handlers['mail_trusted_senders'] = () => trusted;
      const store = await setUp();
      expect(store.trustedSenders()).toEqual([
        { accountId: 'a1', address: 'ana@example.com', addedAt: new Date('2026-11-18T10:00:00Z') },
      ]);
    });

    it('trusts through the engine, reloads the recomputed messages, and undo untrusts', async () => {
      const store = await setUp();
      bridge.handlers['mail_trust_sender'] = () => {
        messages = [message({ trustedSender: true })];
        return undefined;
      };
      const undo = store.trustSender('a1', 'ANA@example.com');
      await settle();
      expect(bridge.callsOf('mail_trust_sender')).toEqual([
        { accountId: 'a1', address: 'ANA@example.com' },
      ]);
      expect(byId(store, 'm1')!.trustedSender).toBe(true);

      bridge.handlers['mail_untrust_sender'] = () => {
        messages = [message()];
        return undefined;
      };
      undo();
      undo();
      await settle();
      expect(bridge.callsOf('mail_untrust_sender')).toEqual([
        { accountId: 'a1', address: 'ANA@example.com' },
      ]);
      expect(byId(store, 'm1')!.trustedSender).toBe(false);
    });

    it('shows the recomputed verdict of an opened message when its sender is trusted or untrusted', async () => {
      const suspicious: SecurityAssessment = {
        verdict: 'suspicious',
        headline: 'Lookalike domain',
        summary: 'The sender imitates a known domain.',
        findings: [],
        hiddenLayers: [],
      };
      const informational: SecurityAssessment = {
        ...suspicious,
        verdict: 'informational',
        headline: 'Trusted sender',
      };
      messages = [message({ security: suspicious })];
      bridge.handlers['mail_message_body'] = (): MessageBodyDto => ({
        body: [{ inlines: [{ kind: 'text', text: 'Full text' }] }],
        security: suspicious,
        attachments: [],
        images: [],
        invite: null,
        verified: true,
        trustedSender: false,
      });
      const store = await setUp();
      await store.loadBody('m1');
      expect(byId(store, 'm1')!.security).toEqual(suspicious);

      bridge.handlers['mail_trust_sender'] = () => {
        messages = [message({ trustedSender: true, security: informational })];
        return undefined;
      };
      const undo = store.trustSender('a1', 'ana@example.com');
      await settle();
      expect(byId(store, 'm1')!.security).toEqual(informational);
      expect(byId(store, 'm1')!.body).toEqual([{ inlines: [{ kind: 'text', text: 'Full text' }] }]);

      bridge.handlers['mail_untrust_sender'] = () => {
        messages = [message({ security: suspicious })];
        return undefined;
      };
      undo();
      await settle();
      expect(byId(store, 'm1')!.security).toEqual(suspicious);
    });

    it('clears the old verdict of an opened message when trusting leaves nothing to report', async () => {
      const suspicious: SecurityAssessment = {
        verdict: 'suspicious',
        headline: 'Lookalike domain',
        summary: 'The sender imitates a known domain.',
        findings: [],
        hiddenLayers: [],
      };
      messages = [message({ security: suspicious })];
      bridge.handlers['mail_message_body'] = (): MessageBodyDto => ({
        body: [{ inlines: [{ kind: 'text', text: 'Full text' }] }],
        security: suspicious,
        attachments: [],
        images: [],
        invite: null,
        verified: true,
        trustedSender: false,
      });
      const store = await setUp();
      await store.loadBody('m1');

      bridge.handlers['mail_trust_sender'] = () => {
        messages = [message({ trustedSender: true, security: null })];
        return undefined;
      };
      store.trustSender('a1', 'ana@example.com');
      await settle();
      expect(byId(store, 'm1')!.security).toBeNull();
    });

    it('takes the fresh verdict of an opened message when the stored inspection changes for another reason', async () => {
      const caution: SecurityAssessment = {
        verdict: 'caution',
        headline: 'Link mismatch',
        summary: 'A link goes somewhere else than it says.',
        findings: [],
        hiddenLayers: [],
      };
      const suspicious: SecurityAssessment = {
        ...caution,
        verdict: 'suspicious',
        headline: 'Lookalike domain',
      };
      messages = [message({ bodyLoaded: true, security: caution })];
      bridge.handlers['mail_message_body'] = (): MessageBodyDto => ({
        body: [{ inlines: [{ kind: 'text', text: 'Full text' }] }],
        security: caution,
        attachments: [],
        images: [],
        invite: null,
        verified: true,
        trustedSender: false,
      });
      const store = await setUp();
      await store.loadBody('m1');
      expect(byId(store, 'm1')!.security).toEqual(caution);

      // A detector update rescanned the stored message: same sender trust, new verdict.
      messages = [message({ bodyLoaded: true, security: suspicious })];
      bridge.emit('mail://changed', undefined);
      await settle();
      expect(byId(store, 'm1')!.security).toEqual(suspicious);
      expect(byId(store, 'm1')!.body).toEqual([{ inlines: [{ kind: 'text', text: 'Full text' }] }]);
      expect(byId(store, 'm1')!.bodyLoaded).toBe(true);

      // A rescan that leaves nothing to report clears the banner too.
      messages = [message({ bodyLoaded: true, security: null })];
      bridge.emit('mail://changed', undefined);
      await settle();
      expect(byId(store, 'm1')!.security).toBeNull();
    });

    it('keeps the verdict of an opened message while the list has no inspection for it', async () => {
      const caution: SecurityAssessment = {
        verdict: 'caution',
        headline: 'Link mismatch',
        summary: 'A link goes somewhere else than it says.',
        findings: [],
        hiddenLayers: [],
      };
      messages = [message({ bodyLoaded: false, security: null })];
      bridge.handlers['mail_message_body'] = (): MessageBodyDto => ({
        body: [{ inlines: [{ kind: 'text', text: 'Full text' }] }],
        security: caution,
        attachments: [],
        images: [],
        invite: null,
        verified: true,
        trustedSender: false,
      });
      const store = await setUp();
      await store.loadBody('m1');
      bridge.emit('mail://changed', undefined);
      await settle();
      expect(byId(store, 'm1')!.security).toEqual(caution);
    });

    it('a local draft always shows its latest text: it never keeps a body from before', async () => {
      messages = [message({ id: 'd1', folder: 'drafts', bodyLoaded: true, draftText: 'First' })];
      const store = await setUp();
      expect(byId(store, 'd1')!.bodyLoaded).toBe(true);
      messages = [message({ id: 'd1', folder: 'drafts', bodyLoaded: true, draftText: 'Second' })];
      bridge.emit('mail://changed', undefined);
      await settle();
      expect(byId(store, 'd1')!.draftText).toBe('Second');
      expect(byId(store, 'd1')!.body).toEqual([{ inlines: [{ kind: 'text', text: 'Second' }] }]);
    });

    it('without `inspected` (an older desktop side) bodyLoaded tells whether the verdict is fresh', async () => {
      const caution: SecurityAssessment = {
        verdict: 'caution',
        headline: 'Link mismatch',
        summary: 'A link goes somewhere else than it says.',
        findings: [],
        hiddenLayers: [],
      };
      const old = (partial: Partial<MessageDto>): MessageDto => {
        const { inspected: _inspected, ...dto } = message(partial);
        return dto;
      };
      messages = [old({ bodyLoaded: false, security: null })];
      bridge.handlers['mail_message_body'] = (): MessageBodyDto => ({
        body: [{ inlines: [{ kind: 'text', text: 'Full text' }] }],
        security: caution,
        attachments: [],
        images: [],
        invite: null,
        verified: true,
        trustedSender: false,
      });
      const store = await setUp();
      await store.loadBody('m1');
      // No inspection behind the list item: the known verdict stays.
      bridge.emit('mail://changed', undefined);
      await settle();
      expect(byId(store, 'm1')!.security).toEqual(caution);
      // An inspection behind it (bodyLoaded): the list's verdict wins.
      messages = [old({ bodyLoaded: true, security: null })];
      bridge.emit('mail://changed', undefined);
      await settle();
      expect(byId(store, 'm1')!.security).toBeNull();
    });

    it('keeps the verdict of an opened local message the store never inspected', async () => {
      const caution: SecurityAssessment = {
        verdict: 'caution',
        headline: 'Link mismatch',
        summary: 'A link goes somewhere else than it says.',
        findings: [],
        hiddenLayers: [],
      };
      // A local copy: its body is known (bodyLoaded) but no inspection backs the list item.
      const local = {
        folder: 'sent' as const,
        bodyLoaded: true,
        inspected: false,
        security: null,
        attachments: [],
      };
      messages = [message(local)];
      bridge.handlers['mail_message_body'] = (): MessageBodyDto => ({
        body: [{ inlines: [{ kind: 'text', text: 'Full text' }] }],
        security: caution,
        attachments: [],
        images: [],
        invite: null,
        verified: true,
        trustedSender: false,
      });
      const store = await setUp();
      await store.loadBody('m1');
      bridge.emit('mail://changed', undefined);
      await settle();
      expect(byId(store, 'm1')!.security).toEqual(caution);
      expect(byId(store, 'm1')!.body).toEqual([{ inlines: [{ kind: 'text', text: 'Full text' }] }]);

      // Once inspected, the list's verdict wins again.
      messages = [message({ ...local, inspected: true })];
      bridge.emit('mail://changed', undefined);
      await settle();
      expect(byId(store, 'm1')!.security).toBeNull();
    });

    it('says why trusting failed', async () => {
      const store = await setUp();
      bridge.fail('mail_trust_sender', 'That is not a single email address.');
      store.trustSender('a1', 'nobody');
      await settle();
      expect(toastTexts()).toContain(
        'Couldn’t change the sender’s trust: That is not a single email address.',
      );
    });

    it('removes an untrusted sender from the list at once and puts it back if that fails', async () => {
      bridge.handlers['mail_trusted_senders'] = () => trusted;
      const store = await setUp();
      bridge.fail('mail_untrust_sender', 'Disk full');
      store.untrustSender('a1', 'ana@example.com');
      expect(store.trustedSenders()).toEqual([]);
      await settle();
      expect(store.trustedSenders().map((t) => t.address)).toEqual(['ana@example.com']);
      expect(toastTexts().some((t) => t.includes('Disk full'))).toBe(true);
    });
  });
});

describe('TauriMailStore while the desktop side opens the store', () => {
  let bridge: FakeTauriBridge;
  let opening: boolean;

  function create(giveUpMs = 60_000): MailStore {
    TestBed.configureTestingModule({
      providers: [
        { provide: TauriBridge, useValue: bridge },
        { provide: MailStore, useClass: TauriMailStore },
        { provide: CLOCK, useValue: () => TEST_NOW },
        { provide: MAIL_RELOAD_COALESCE_MS, useValue: 0 },
        { provide: STARTING_GIVE_UP_MS, useValue: giveUpMs },
      ],
    });
    return TestBed.inject(MailStore);
  }

  beforeEach(() => {
    bridge = new FakeTauriBridge();
    opening = true;
    bridge.handlers['mail_accounts'] = () => {
      if (opening) throw { code: 'tabMailStarting', message: 'Still opening' };
      return [account()];
    };
    bridge.handlers['mail_messages'] = () => [message()];
  });

  afterEach(() => TestBed.inject(ToastService).clear());

  it('loads by retrying even when the open event was missed, then stops retrying', async () => {
    const store = create();
    await settle();
    expect(store.starting()).toBe(true);
    opening = false;
    await store.ready();
    expect(store.starting()).toBe(false);
    expect(store.messages().map((m) => m.id)).toEqual(['m1']);
    const calls = bridge.callsOf('mail_accounts').length;
    await settle(600);
    expect(bridge.callsOf('mail_accounts').length).toBe(calls);
  });

  it('stops retrying on another error and offers to try again', async () => {
    const store = create();
    await settle();
    bridge.handlers['mail_accounts'] = () => {
      throw { code: 'tabMailOpenFailed', message: 'Tabellarius could not open your mail.' };
    };
    await settle(600);
    expect(store.starting()).toBe(false);
    expect((store.openError() as { code: string }).code).toBe('tabMailOpenFailed');
    expect(toastTexts()).toEqual([]);
    const calls = bridge.callsOf('mail_accounts').length;
    await settle(600);
    expect(bridge.callsOf('mail_accounts').length).toBe(calls);

    // "Try again": the desktop side opens it this time.
    bridge.handlers['mail_accounts'] = () => [account()];
    await store.retryOpen();
    expect(bridge.callsOf('mail_retry_open')).toEqual([{}]);
    expect(store.openError()).toBeNull();
    expect(store.accounts().map((a) => a.id)).toEqual(['a1']);
  });

  it('gives up waiting after the limit instead of spinning forever', async () => {
    const store = create(0);
    await settle();
    expect(store.starting()).toBe(false);
    expect((store.openError() as { code: string }).code).toBe('tabMailStarting');
  });

  it('stops retrying once destroyed', async () => {
    create();
    await settle();
    const calls = bridge.callsOf('mail_accounts').length;
    TestBed.resetTestingModule();
    await settle(600);
    expect(bridge.callsOf('mail_accounts').length).toBe(calls);
  });

  const toastTexts = () =>
    TestBed.inject(ToastService)
      .toasts()
      .map((t) => t.message);
});

describe('TauriMailStore writes', () => {
  let bridge: FakeTauriBridge;
  let messages: MessageDto[];

  async function create(coalesceMs = 0): Promise<MailStore> {
    TestBed.configureTestingModule({
      providers: [
        { provide: TauriBridge, useValue: bridge },
        { provide: MailStore, useClass: TauriMailStore },
        { provide: CLOCK, useValue: () => TEST_NOW },
        { provide: UNDO_WINDOW_MS, useValue: UNDO_MS },
        { provide: MAIL_RELOAD_COALESCE_MS, useValue: coalesceMs },
      ],
    });
    const store = TestBed.inject(MailStore);
    await store.ready();
    return store;
  }

  /** Answers of a command, released one by one by the test. */
  function held(command: string): ((value: unknown) => void)[] {
    const answers: ((value: unknown) => void)[] = [];
    bridge.handlers[command] = () => new Promise((resolve) => answers.push(resolve));
    return answers;
  }

  beforeEach(() => {
    bridge = new FakeTauriBridge();
    messages = [message({ id: 'd1', folder: 'drafts', bodyLoaded: true, draftText: 'v0' })];
    bridge.handlers['mail_accounts'] = () => [account()];
    bridge.handlers['mail_messages'] = () => messages;
  });

  afterEach(() => TestBed.inject(ToastService).clear());

  it('sends two saves of the same draft one after the other, in order', async () => {
    const store = await create();
    const answers = held('mail_save_draft');
    store.saveDraft({ ...DRAFT, draftId: 'd1', text: 'first' });
    store.saveDraft({ ...DRAFT, draftId: 'd1', text: 'second' });
    await settle();
    expect(bridge.callsOf('mail_save_draft').length).toBe(1);
    answers[0]!(message({ id: 'd1', folder: 'drafts', bodyLoaded: true, draftText: 'first' }));
    await settle();
    const texts = bridge
      .callsOf('mail_save_draft')
      .map((a) => (a['draft'] as { text: string }).text);
    expect(texts).toEqual(['first', 'second']);
    answers[1]!(message({ id: 'd1', folder: 'drafts', bodyLoaded: true, draftText: 'second' }));
    await settle();
    expect(store.messages().find((m) => m.id === 'd1')?.draftText).toBe('second');
  });

  it('discards a draft only after its pending save', async () => {
    const store = await create();
    const answers = held('mail_save_draft');
    store.saveDraft({ ...DRAFT, draftId: 'd1', text: 'last words' });
    store.discardDraft('d1');
    await settle(UNDO_MS + 10);
    expect(bridge.callsOf('mail_discard_draft')).toEqual([]);
    answers[0]!(message({ id: 'd1', folder: 'drafts', bodyLoaded: true }));
    await settle();
    expect(bridge.calls.map((c) => c.command).filter((c) => c.startsWith('mail_save') || c.startsWith('mail_discard'))).toEqual([
      'mail_save_draft',
      'mail_discard_draft',
    ]);
  });

  it('keeps flag changes of one message in order', async () => {
    messages = [message()];
    const store = await create();
    const answers = held('mail_set_flag');
    store.toggleFlag('m1');
    store.toggleFlag('m1');
    await settle();
    expect(bridge.callsOf('mail_set_flag')).toEqual([{ id: 'm1', flagged: true }]);
    answers[0]!(undefined);
    await settle();
    expect(bridge.callsOf('mail_set_flag')).toEqual([
      { id: 'm1', flagged: true },
      { id: 'm1', flagged: false },
    ]);
  });

  it('a change event during a reload is not lost', async () => {
    messages = [message()];
    const store = await create(10);
    const answers = held('mail_messages');
    bridge.emit('mail://changed');
    await settle(20);
    expect(answers.length).toBe(1);
    bridge.emit('mail://changed');
    await settle(20);
    expect(answers.length).toBe(2);
    answers[0]!([message({ id: 'm3' })]);
    answers[1]!([message({ id: 'm4' })]);
    await settle();
    expect(store.messages().map((m) => m.id)).toEqual(['m4']);
  });
});

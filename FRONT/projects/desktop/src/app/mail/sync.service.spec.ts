import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { TauriBridge } from '../tauri-bridge';
import { TEST_NOW, testProviders } from '../testing';
import { FakeTauriBridge } from '../testing/fake-tauri-bridge';
import { AccountDto, FolderDto, MessageDto } from './mail-dto';
import { MailStore } from './mail-store';
import { SyncService } from './sync.service';
import { MAIL_RELOAD_COALESCE_MS, TauriMailStore } from './tauri-mail-store';

const ACCOUNT: AccountDto = {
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
};

const MESSAGE: MessageDto = {
  id: 'm1',
  accountId: 'a1',
  folder: 'inbox',
  date: TEST_NOW.toISOString(),
  from: { name: 'Ana', email: 'ana@example.com' },
  to: 'you@example.com',
  cc: '',
  subject: 'Hello',
  preview: 'Short preview',
  bodyLoaded: false,
  unread: true,
  flagged: false,
  verified: true,
  attachments: [],
  images: [],
  security: null,
  invite: null,
  trustedSender: false,
  draftText: null,
};

describe('SyncService', () => {
  let bridge: FakeTauriBridge;
  let finish: () => void;

  async function setUp(
    messages: MessageDto[],
    accounts: AccountDto[] = [ACCOUNT],
    folders: FolderDto[] = [],
  ): Promise<SyncService> {
    bridge = new FakeTauriBridge();
    bridge.handlers['mail_accounts'] = () => accounts;
    bridge.handlers['mail_messages'] = () => messages;
    bridge.handlers['mail_folders'] = () => folders;
    bridge.handlers['mail_sync'] = () =>
      new Promise((resolve) => (finish = () => resolve({ added: 0 })));
    TestBed.configureTestingModule({
      providers: [
        ...testProviders(),
        { provide: MailStore, useClass: TauriMailStore },
        { provide: TauriBridge, useValue: bridge },
        { provide: MAIL_RELOAD_COALESCE_MS, useValue: 0 },
      ],
    });
    await TestBed.inject(MailStore).ready();
    return TestBed.inject(SyncService);
  }

  afterEach(() => TestBed.inject(ToastService).clear());

  it('syncs in the background, without covering the app, when mail is cached', async () => {
    const sync = await setUp([MESSAGE]);
    const done = sync.start();
    await new Promise((resolve) => setTimeout(resolve));
    expect(sync.syncing()).toBe(true);
    expect(sync.blocking()).toBe(false);
    finish();
    await done;
    expect(sync.syncing()).toBe(false);
  });

  it('covers the app while there is no mail to show yet', async () => {
    const sync = await setUp([]);
    const done = sync.start();
    await new Promise((resolve) => setTimeout(resolve));
    expect(sync.blocking()).toBe(true);
    finish();
    await done;
    expect(sync.blocking()).toBe(false);
  });

  const added: AccountDto = { ...ACCOUNT, id: 'a2', label: 'New', email: 'new@example.com' };
  const inbox = (accountId: string, synced: boolean): FolderDto => ({
    key: 'inbox',
    accountId,
    role: 'inbox',
    name: 'Inbox',
    parentKey: null,
    selectable: true,
    subscribed: true,
    unread: 0,
    total: 0,
    synced,
  });

  it('covers the app for a newly added account that has no mail and never synced', async () => {
    const sync = await setUp([MESSAGE], [ACCOUNT, added], [inbox('a1', true), inbox('a2', false)]);
    const done = sync.start();
    await new Promise((resolve) => setTimeout(resolve));
    expect(sync.blocking()).toBe(true);
    finish();
    await done;
  });

  it('does not cover the app for an account that synced and is simply empty', async () => {
    const sync = await setUp([MESSAGE], [ACCOUNT, added], [inbox('a1', true), inbox('a2', true)]);
    const done = sync.start();
    await new Promise((resolve) => setTimeout(resolve));
    expect(sync.blocking()).toBe(false);
    finish();
    await done;
  });

  it('stops covering the app when the sync fails', async () => {
    const sync = await setUp([]);
    bridge.fail('mail_sync', 'No connection');
    await sync.start();
    expect(sync.blocking()).toBe(false);
    expect(sync.syncing()).toBe(false);
  });
});

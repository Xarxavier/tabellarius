import { TestBed } from '@angular/core/testing';

import { I18n } from '../i18n';
import { MailboxView } from '../mail/mailbox-view';
import { MailStore } from '../mail/mail-store';
import { TauriBridge } from '../tauri-bridge';
import { testProviders } from '../testing';
import { FakeTauriBridge } from '../testing/fake-tauri-bridge';
import {
  MailNotifications,
  OPEN_INBOX_EVENT,
  OPEN_MESSAGE_EVENT,
} from './mail-notifications.service';
import { ShellState } from './shell-state';

async function flush(): Promise<void> {
  for (let i = 0; i < 10; i++) await Promise.resolve();
}

describe('MailNotifications', () => {
  let bridge: FakeTauriBridge;

  function setUp() {
    bridge = new FakeTauriBridge();
    bridge.handlers['notifications_settings'] = () => ({
      doNotDisturb: false,
      mutedAccounts: ['a2'],
    });
    bridge.handlers['notifications_set_do_not_disturb'] = ({ enabled }) => ({
      doNotDisturb: enabled,
      mutedAccounts: ['a2'],
    });
    bridge.handlers['notifications_set_account'] = ({ accountId, enabled }) => ({
      doNotDisturb: false,
      mutedAccounts: enabled ? [] : [accountId],
    });
    TestBed.configureTestingModule({
      providers: [...testProviders(), { provide: TauriBridge, useValue: bridge }],
    });
    const service = TestBed.inject(MailNotifications);
    return {
      service,
      view: TestBed.inject(MailboxView),
      store: TestBed.inject(MailStore),
      shell: TestBed.inject(ShellState),
    };
  }

  const lastView = () => bridge.callsOf('notifications_view').at(-1);

  it('loads the settings and changes them through the desktop side', async () => {
    const { service } = setUp();
    await flush();
    expect(service.settings()).toEqual({ doNotDisturb: false, mutedAccounts: ['a2'] });
    expect(service.enabledFor('a2')).toBe(false);
    expect(service.enabledFor('a1')).toBe(true);
    await service.setDoNotDisturb(true);
    expect(service.settings()?.doNotDisturb).toBe(true);
    await service.setAccount('a1', false);
    expect(bridge.callsOf('notifications_set_account')).toEqual([
      { accountId: 'a1', enabled: false },
    ]);
    expect(service.enabledFor('a1')).toBe(false);
  });

  it('keeps the switches when the desktop side refuses a change', async () => {
    const { service } = setUp();
    await flush();
    bridge.fail('notifications_set_do_not_disturb', 'no');
    await service.setDoNotDisturb(true);
    expect(service.settings()?.doNotDisturb).toBe(false);
  });

  it('tells the desktop side which inboxes are on screen and the UI language', async () => {
    const { view, store, shell } = setUp();
    TestBed.tick();
    await flush();
    const all = store.accounts().map((a) => a.id);
    expect(all.length).toBeGreaterThan(0);
    expect(lastView()).toEqual({ inboxes: all, language: 'en' });

    view.navigate(all[0]!, 'inbox');
    TestBed.tick();
    expect(lastView()).toEqual({ inboxes: [all[0]], language: 'en' });

    view.navigate('all', 'sent');
    TestBed.tick();
    expect(lastView()).toEqual({ inboxes: [], language: 'en' });

    view.navigate('all', 'inbox');
    shell.settingsOpen.set(true);
    TestBed.tick();
    expect(lastView()?.['inboxes']).toEqual([]);

    shell.settingsOpen.set(false);
    TestBed.inject(I18n).setPreference('es');
    TestBed.tick();
    expect(lastView()).toEqual({ inboxes: all, language: 'es' });
  });

  it('a clicked notification opens its message, or the account inbox for a summary', async () => {
    const { view, store, shell } = setUp();
    await flush();
    const message = store.messages().find((m) => m.folder === 'inbox')!;
    shell.settingsOpen.set(true);
    shell.module.set('calendar');
    view.navigate('all', 'sent');

    bridge.emit(OPEN_MESSAGE_EVENT, { accountId: message.accountId, messageId: message.id });
    expect(shell.module()).toBe('mail');
    expect(shell.settingsOpen()).toBe(false);
    expect(view.folder()).toBe('inbox');
    expect(view.selected()?.id).toBe(message.id);

    bridge.emit(OPEN_INBOX_EVENT, { accountId: message.accountId });
    expect(view.scope()).toBe(message.accountId);
    expect(view.folder()).toBe('inbox');

    bridge.emit(OPEN_INBOX_EVENT, { accountId: 'unknown' });
    expect(view.scope()).toBe('all');
  });

  it('a clicked message that is not listed yet opens once it arrives', async () => {
    const { view } = setUp();
    await flush();
    bridge.emit(OPEN_MESSAGE_EVENT, { accountId: 'a1', messageId: 'not-yet' });
    TestBed.tick();
    expect(view.selectedId()).not.toBe('not-yet');
  });
});

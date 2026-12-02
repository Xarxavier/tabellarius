import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { App } from './app';
import { CalendarStore } from './calendar/calendar-store';
import { TauriCalendarStore } from './calendar/tauri-calendar-store';
import { DesktopBridge } from './desktop-bridge';
import { MailStore } from './mail/mail-store';
import { TauriMailStore } from './mail/tauri-mail-store';
import { ShellState } from './shell/shell-state';
import { TauriBridge } from './tauri-bridge';
import { testProviders } from './testing';
import { FakeTauriBridge } from './testing/fake-tauri-bridge';
import { Vault } from './vault/vault';

const settle = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms));

describe('desktop shell', () => {
  beforeEach(() => {
    TestBed.configureTestingModule({
      imports: [App],
      providers: [
        ...testProviders(),
        { provide: DesktopBridge, useValue: { available: false } },
      ],
    });
  });

  afterEach(() => TestBed.inject(ToastService).clear());

  async function render() {
    const fixture = TestBed.createComponent(App);
    await fixture.whenStable();
    // First sync starts shortly after the first paint.
    await settle(400);
    await fixture.whenStable();
    return fixture;
  }

  it('renders the dock, list and sheet, syncs and opens the most urgent message', async () => {
    const fixture = await render();
    const root = fixture.nativeElement as HTMLElement;
    expect(root.querySelector('tab-dock')).not.toBeNull();
    expect(root.querySelector('tab-message-list h1')?.textContent).toBe('Unified inbox');
    expect(root.querySelector('.sync-pill')?.textContent).toContain('Synced');
    expect(root.querySelector('tab-reading-sheet .p-subject')?.textContent).toBe(
      'Action required: your account is limited',
    );
    expect(root.querySelector('tab-security-hud')).not.toBeNull();
    expect(TestBed.inject(ToastService).toasts().map((t) => t.message)).toContain('2 new messages');
  });

  it('Ctrl+K toggles the command palette', async () => {
    const fixture = await render();
    const shell = TestBed.inject(ShellState);
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true, cancelable: true }));
    await fixture.whenStable();
    expect(shell.paletteOpen()).toBe(true);
    expect((fixture.nativeElement as HTMLElement).querySelector('[role=dialog][aria-label="Command palette"]')).not.toBeNull();
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true, cancelable: true }));
    await fixture.whenStable();
    expect(shell.paletteOpen()).toBe(false);
  });

  it('locking the app shows the lock screen and unlocking needs a password', async () => {
    const fixture = await render();
    const root = fixture.nativeElement as HTMLElement;
    TestBed.inject(Vault).lock();
    await fixture.whenStable();
    const form = root.querySelector<HTMLFormElement>('tab-lock-screen form')!;
    form.dispatchEvent(new Event('submit', { cancelable: true }));
    await fixture.whenStable();
    expect(root.querySelector('#lock-err')?.textContent).toContain('Enter the app lock password.');

    root.querySelector<HTMLInputElement>('#lock-pass')!.value = 'correct horse';
    form.dispatchEvent(new Event('submit', { cancelable: true }));
    await settle();
    await fixture.whenStable();
    expect(root.querySelector('tab-lock-screen')).toBeNull();
  });

  it('opens the assistant with an inbox summary', async () => {
    const fixture = await render();
    const root = fixture.nativeElement as HTMLElement;
    root.querySelector<HTMLButtonElement>('.ai-orb')!.click();
    await fixture.whenStable();
    const panel = root.querySelector('tab-assistant-panel')!;
    expect(panel.textContent).toContain('MAIL = UNTRUSTED DATA');
    expect(panel.textContent).toContain('Flagged by security');
    expect(panel.querySelector('.homoglyph')).not.toBeNull();
  });
});

describe('desktop shell, first run', () => {
  it('shows the add-account flow instead of the mailbox and does not sync', async () => {
    const bridge = new FakeTauriBridge();
    bridge.handlers['mail_accounts'] = () => [];
    bridge.handlers['mail_messages'] = () => [];
    bridge.handlers['mail_capabilities'] = () => ({ microsoftAvailable: true, windowsAccountsAvailable: false, presets: [] });
    bridge.handlers['calendar_load'] = () => ({ calendars: [], events: [] });
    TestBed.configureTestingModule({
      imports: [App],
      providers: [
        ...testProviders(),
        { provide: MailStore, useClass: TauriMailStore },
        { provide: CalendarStore, useClass: TauriCalendarStore },
        { provide: TauriBridge, useValue: bridge },
        { provide: DesktopBridge, useValue: { available: false } },
      ],
    });
    const fixture = TestBed.createComponent(App);
    await fixture.whenStable();
    await settle(400);
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(root.querySelector('tab-add-accounts h1')?.textContent).toBe('Add your mail accounts');
    expect(root.querySelector('tab-message-list')).toBeNull();
    expect([...root.querySelectorAll('.provider strong')].map((s) => s.textContent)).toEqual(['Microsoft', 'Other']);
    expect(bridge.callsOf('mail_sync')).toEqual([]);
    expect(root.querySelector('.sync-pill')?.textContent).toContain('Not synced yet');
    TestBed.inject(ToastService).clear();
  });
});

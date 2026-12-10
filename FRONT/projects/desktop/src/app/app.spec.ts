import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { App } from './app';
import { CalendarStore } from './calendar/calendar-store';
import { CalendarView } from './calendar/calendar-view';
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
      providers: [...testProviders(), { provide: DesktopBridge, useValue: { available: false } }],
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

  it('renders the sidebar, list and sheet, syncs and opens the most urgent message', async () => {
    const fixture = await render();
    const root = fixture.nativeElement as HTMLElement;
    expect(root.querySelector('tab-folder-tree')).not.toBeNull();
    expect(root.querySelector('tab-backdrop')).not.toBeNull();
    expect(root.querySelector('.panel tab-message-list')).not.toBeNull();
    // The toolbar offers every command by name.
    const toolbar = root.querySelector<HTMLElement>('[role="toolbar"][aria-label="App toolbar"]')!;
    expect(toolbar).not.toBeNull();
    const tools = [...toolbar.querySelectorAll<HTMLButtonElement>('button')];
    expect(tools.every((b) => b.getAttribute('aria-label'))).toBe(true);
    expect(tools.map((b) => b.getAttribute('aria-label'))).toEqual(
      expect.arrayContaining([
        'New message',
        'Mail',
        'Calendar',
        'Assistant',
        'Settings',
        'App unlocked. Lock now',
      ]),
    );
    expect(root.querySelector('.tbar .crumb:not([aria-hidden])')?.textContent).toBe(
      'All accounts / Inbox',
    );
    expect(root.querySelector('tab-message-list h1')?.textContent).toBe('Unified inbox');
    expect(root.querySelector('.sync-pill')?.textContent).toContain('Synced');
    expect(root.querySelector('tab-reading-sheet .p-subject')?.textContent).toBe(
      'Action required: your account is limited',
    );
    expect(root.querySelector('tab-security-hud')).not.toBeNull();
    expect(
      TestBed.inject(ToastService)
        .toasts()
        .map((t) => t.message),
    ).toContain('2 new messages');
  });

  it('replying opens the composer in place of the reading pane, quoting the original', async () => {
    Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;
    Range.prototype.getBoundingClientRect ??= () =>
      ({ top: 0, left: 0, bottom: 0, right: 0, width: 0, height: 0 }) as DOMRect;
    const fixture = await render();
    const root = fixture.nativeElement as HTMLElement;
    const subject = root.querySelector('tab-reading-sheet .p-subject')?.textContent;
    (root.querySelector('tab-reading-sheet [aria-label="Reply"]') as HTMLButtonElement).click();
    fixture.detectChanges();
    for (let i = 0; i < 100 && !root.querySelector('tab-compose .c-editor'); i++) {
      await settle(20);
      fixture.detectChanges();
    }
    expect(root.querySelector('tab-reading-sheet')).toBeNull();
    expect(root.querySelector('tab-message-list')).not.toBeNull();
    const compose = root.querySelector('tab-compose')!;
    expect((compose.querySelector('#c-subj') as HTMLInputElement).value).toBe(`Re: ${subject}`);
    expect(compose.querySelector('.c-warn')).not.toBeNull();
    expect(compose.querySelector('.c-editor blockquote')?.textContent?.length).toBeGreaterThan(0);
    expect(compose.querySelector('.c-editor')?.textContent).toContain('wrote:');
  });

  it('Ctrl+K toggles the command palette', async () => {
    const fixture = await render();
    const shell = TestBed.inject(ShellState);
    document.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'k', ctrlKey: true, cancelable: true }),
    );
    await fixture.whenStable();
    expect(shell.paletteOpen()).toBe(true);
    expect(
      (fixture.nativeElement as HTMLElement).querySelector(
        '[role=dialog][aria-label="Command palette"]',
      ),
    ).not.toBeNull();
    document.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'k', ctrlKey: true, cancelable: true }),
    );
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

  describe('toolbar', () => {
    const tool = (root: HTMLElement, label: string) =>
      root.querySelector<HTMLButtonElement>(`[role="toolbar"] button[aria-label="${label}"]`)!;

    it('creates a message in mail and an event in the calendar', async () => {
      const fixture = await render();
      const root = fixture.nativeElement as HTMLElement;
      const shell = TestBed.inject(ShellState);
      const calendar = TestBed.inject(CalendarView);

      tool(root, 'New message').click();
      await fixture.whenStable();
      expect(shell.compose()).not.toBeNull();
      expect(calendar.editor()).toBeNull();
      shell.compose.set(null);

      tool(root, 'Calendar').click();
      await fixture.whenStable();
      expect(tool(root, 'Calendar').getAttribute('aria-pressed')).toBe('true');
      expect(root.querySelector('tab-folder-tree')).toBeNull();
      tool(root, 'New event').click();
      await fixture.whenStable();
      expect(calendar.editor()?.mode).toBe('create');
      expect(shell.compose()).toBeNull();
      calendar.editor.set(null);
    });

    it('switching module closes Settings, and New writes a message from Settings', async () => {
      const fixture = await render();
      const root = fixture.nativeElement as HTMLElement;
      const shell = TestBed.inject(ShellState);
      shell.module.set('calendar');
      tool(root, 'Settings').click();
      await fixture.whenStable();
      expect(shell.settingsOpen()).toBe(true);
      expect(root.querySelector('.tbar .crumb:not([aria-hidden])')?.textContent).toBe('Settings');
      // From Settings, New is a message even though the calendar is the module underneath.
      expect(tool(root, 'New message')).not.toBeNull();

      tool(root, 'Mail').click();
      await fixture.whenStable();
      expect(shell.settingsOpen()).toBe(false);
      expect(shell.module()).toBe('mail');
      expect(tool(root, 'Mail').getAttribute('aria-pressed')).toBe('true');
    });

    it('creates nothing while the add-account flow is shown', async () => {
      const fixture = await render();
      const root = fixture.nativeElement as HTMLElement;
      const shell = TestBed.inject(ShellState);
      const calendar = TestBed.inject(CalendarView);
      shell.module.set('calendar');
      shell.addingAccount.set(true);
      await fixture.whenStable();
      const create = tool(root, 'New message');
      expect(create.disabled).toBe(true);
      expect(root.querySelector('.tbar .crumb')).toBeNull();
      // Even if invoked (a disabled button can still be clicked programmatically in tests).
      create.disabled = false;
      create.click();
      await fixture.whenStable();
      expect(calendar.editor()).toBeNull();
      expect(shell.compose()).toBeNull();
      shell.addingAccount.set(false);
    });
  });

  it('opens the assistant with an inbox summary', async () => {
    const fixture = await render();
    const root = fixture.nativeElement as HTMLElement;
    root.querySelector<HTMLButtonElement>('.tbar [aria-label="Assistant"]')!.click();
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
    bridge.handlers['mail_capabilities'] = () => ({
      microsoftAvailable: true,
      windowsAccountsAvailable: false,
      presets: [],
    });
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
    expect([...root.querySelectorAll('.provider strong')].map((s) => s.textContent)).toEqual([
      'Microsoft',
      'Other',
    ]);
    expect(bridge.callsOf('mail_sync')).toEqual([]);
    expect(root.querySelector('.sync-pill')?.textContent).toContain('Not synced yet');
    TestBed.inject(ToastService).clear();
  });
});

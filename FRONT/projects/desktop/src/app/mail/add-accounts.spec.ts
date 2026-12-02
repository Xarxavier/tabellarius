import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { TauriBridge } from '../tauri-bridge';
import { TEST_NOW } from '../testing';
import { FakeTauriBridge } from '../testing/fake-tauri-bridge';
import { AddAccounts } from './add-accounts';
import { AccountDto, MailCapabilities, WindowsAccountDto } from './mail-dto';
import { CLOCK, MailStore } from './mail-store';
import { TauriMailStore } from './tauri-mail-store';

const settle = () => new Promise((resolve) => setTimeout(resolve));

const CAPS: MailCapabilities = {
  microsoftAvailable: false,
  windowsAccountsAvailable: false,
  presets: [
    {
      id: 'gmail',
      label: 'Gmail',
      domains: ['gmail.example.com'],
      imap: { host: 'imap.gmail.example.com', port: 993, security: 'tls' },
      smtp: { host: 'smtp.gmail.example.com', port: 465, security: 'tls' },
      note: 'Use an app password.',
    },
    {
      id: 'club',
      label: 'Club',
      domains: ['club.example.net'],
      imap: { host: 'imap.club.example.net', port: 143, security: 'starttls' },
      smtp: { host: 'smtp.club.example.net', port: 587, security: 'starttls' },
      note: null,
    },
  ],
};

const ACCOUNT: AccountDto = {
  id: 'a1',
  label: 'Club',
  email: 'me@club.example.net',
  kind: 'IMAP',
  color: '#6fe0a8',
  provider: 'imap',
  canModify: true,
  canSend: true,
  status: 'connected',
  statusMessage: null,
};

describe('AddAccounts', () => {
  let bridge: FakeTauriBridge;
  let accounts: AccountDto[];

  async function render() {
    TestBed.configureTestingModule({
      imports: [AddAccounts],
      providers: [
        { provide: TauriBridge, useValue: bridge },
        { provide: MailStore, useClass: TauriMailStore },
        { provide: CLOCK, useValue: () => TEST_NOW },
      ],
    });
    const fixture = TestBed.createComponent(AddAccounts);
    await settle();
    await fixture.whenStable();
    return { fixture, root: fixture.nativeElement as HTMLElement };
  }

  function type(root: HTMLElement, selector: string, value: string): void {
    const input = root.querySelector<HTMLInputElement>(selector)!;
    input.value = value;
    input.dispatchEvent(new Event('input'));
  }

  beforeEach(() => {
    bridge = new FakeTauriBridge();
    accounts = [];
    bridge.handlers['mail_capabilities'] = () => CAPS;
    bridge.handlers['mail_accounts'] = () => accounts;
    bridge.handlers['mail_messages'] = () => [];
  });

  afterEach(() => TestBed.inject(ToastService).clear());

  it('shows Google and Other (no Microsoft when unavailable)', async () => {
    const { root } = await render();
    const names = [...root.querySelectorAll('.provider strong')].map((s) => s.textContent);
    expect(names).toEqual(['Google', 'Other']);
  });

  it('prefills the servers from the matching preset, tests the login and forgets the password', async () => {
    let finish!: (dto: AccountDto) => void;
    bridge.handlers['mail_add_imap_account'] = () => new Promise<AccountDto>((resolve) => (finish = resolve));
    const { fixture, root } = await render();
    [...root.querySelectorAll<HTMLButtonElement>('.provider')].find((b) => b.textContent?.includes('Other'))!.click();
    await fixture.whenStable();
    type(root, '#aa-email', 'me@club.example.net');
    type(root, '#aa-pass', 'secret-1');
    await fixture.whenStable();
    expect(root.querySelector<HTMLInputElement>('[aria-label="Incoming (IMAP) server"]')!.value).toBe('imap.club.example.net');

    root.querySelector<HTMLFormElement>('form')!.dispatchEvent(new Event('submit', { cancelable: true }));
    await settle();
    await fixture.whenStable();
    expect(root.querySelector('.wait')?.textContent).toContain('Testing connection');
    expect(root.querySelector('form')).toBeNull();
    expect(bridge.callsOf('mail_add_imap_account')).toEqual([
      {
        input: {
          email: 'me@club.example.net',
          displayName: '',
          label: 'Club',
          username: 'me@club.example.net',
          password: 'secret-1',
          imap: { host: 'imap.club.example.net', port: 143, security: 'starttls' },
          smtp: { host: 'smtp.club.example.net', port: 587, security: 'starttls' },
          presetId: 'club',
        },
      },
    ]);

    accounts = [ACCOUNT];
    finish(ACCOUNT);
    await settle();
    await fixture.whenStable();
    expect(root.querySelector('.added')?.textContent).toContain('me@club.example.net');
    expect(root.querySelector('.added')?.textContent).toContain('CONNECTED');
    expect((fixture.componentInstance as unknown as { password: () => string }).password()).toBe('');
  });

  describe('Microsoft', () => {
    const MS_ACCOUNT: AccountDto = { ...ACCOUNT, id: 'm1', email: 'work@example.com', kind: 'Microsoft', provider: 'microsoft' };
    const WINDOWS: WindowsAccountDto[] = [
      { id: 'organizations|w1', email: 'work@example.com', displayName: 'Work', kind: 'workOrSchool' },
    ];

    function microsoftButton(root: HTMLElement): HTMLButtonElement {
      return [...root.querySelectorAll<HTMLButtonElement>('.provider')].find((b) => b.textContent?.includes('Microsoft'))!;
    }

    function choices(root: HTMLElement): HTMLButtonElement[] {
      return [...root.querySelectorAll<HTMLButtonElement>('.ms-choice')];
    }

    it('opens the browser directly when Windows sign-in is unavailable', async () => {
      bridge.handlers['mail_capabilities'] = () => ({ ...CAPS, microsoftAvailable: true });
      bridge.handlers['mail_add_microsoft_account'] = () => new Promise<AccountDto>(() => undefined);
      const { fixture, root } = await render();
      microsoftButton(root).click();
      await settle();
      await fixture.whenStable();
      expect(root.querySelector('.ms-choices')).toBeNull();
      expect(bridge.callsOf('mail_windows_accounts')).toEqual([]);
      expect(bridge.callsOf('mail_add_microsoft_account')).toEqual([{}]);
      expect(root.querySelector('.wait')?.textContent).toContain('Waiting for the browser');
    });

    it('offers the accounts connected to Windows, a personal account and the browser', async () => {
      bridge.handlers['mail_capabilities'] = () => ({ ...CAPS, microsoftAvailable: true, windowsAccountsAvailable: true });
      bridge.handlers['mail_windows_accounts'] = () => WINDOWS;
      let finish!: (dto: AccountDto) => void;
      bridge.handlers['mail_add_microsoft_account'] = () => new Promise<AccountDto>((resolve) => (finish = resolve));
      const { fixture, root } = await render();
      microsoftButton(root).click();
      await settle();
      await fixture.whenStable();
      expect(microsoftButton(root).getAttribute('aria-expanded')).toBe('true');
      expect(choices(root)[0]!.querySelector('.small')?.textContent).toBe('Work or school');
      expect(choices(root).map((b) => b.querySelector('.grow')?.textContent?.trim())).toEqual([
        'Use work@example.com (connected to Windows)',
        'Use a personal account connected to Windows',
        'Use another account',
      ]);

      choices(root)[0]!.click();
      await settle();
      await fixture.whenStable();
      expect(bridge.callsOf('mail_add_microsoft_account')).toEqual([{ windowsAccountId: 'organizations|w1' }]);
      expect(root.querySelector('.ms-choices')).toBeNull();
      expect(root.querySelector('.wait')?.textContent).toContain('Waiting for Windows');
      expect(root.querySelector('.added button.btn-quiet')).toBeNull();

      accounts = [MS_ACCOUNT];
      finish(MS_ACCOUNT);
      await settle();
      await fixture.whenStable();
      expect(root.querySelector('.wait')).toBeNull();
      expect(root.querySelector('.added')?.textContent).toContain('work@example.com');
    });

    it('says so and waits for the browser when Windows falls back to it', async () => {
      bridge.handlers['mail_capabilities'] = () => ({ ...CAPS, microsoftAvailable: true, windowsAccountsAvailable: true });
      bridge.handlers['mail_windows_accounts'] = () => [];
      let finish!: (dto: AccountDto) => void;
      bridge.handlers['mail_add_microsoft_account'] = () => new Promise<AccountDto>((resolve) => (finish = resolve));
      const { fixture, root } = await render();
      microsoftButton(root).click();
      await settle();
      await fixture.whenStable();
      choices(root)[0]!.click();
      await settle();
      await fixture.whenStable();
      expect(root.querySelector('.wait')?.textContent).toContain('Waiting for Windows');

      bridge.emit('mail://sign-in-fallback');
      await fixture.whenStable();
      expect(TestBed.inject(ToastService).toasts().map((t) => t.message)).toContain(
        'Windows couldn’t sign in this account; continuing in your browser.',
      );
      expect(root.querySelector('.wait')?.textContent).toContain('Waiting for the browser');
      expect(root.querySelector<HTMLButtonElement>('.added button.btn-quiet')?.textContent).toContain('Cancel');

      accounts = [MS_ACCOUNT];
      finish(MS_ACCOUNT);
      await settle();
      await fixture.whenStable();
      expect(bridge.listenerCount('mail://sign-in-fallback')).toBe(0);
    });

    it('signs in a personal account with the Windows dialog, or another account in the browser', async () => {
      bridge.handlers['mail_capabilities'] = () => ({ ...CAPS, microsoftAvailable: true, windowsAccountsAvailable: true });
      bridge.handlers['mail_windows_accounts'] = () => [];
      bridge.handlers['mail_add_microsoft_account'] = () => MS_ACCOUNT;
      const { fixture, root } = await render();
      microsoftButton(root).click();
      await settle();
      await fixture.whenStable();
      expect(choices(root).length).toBe(2);
      choices(root)[0]!.click();
      await settle();
      await fixture.whenStable();

      microsoftButton(root).click();
      await settle();
      await fixture.whenStable();
      choices(root)[1]!.click();
      await settle();
      expect(bridge.callsOf('mail_add_microsoft_account')).toEqual([{ windowsPicker: true }, {}]);
    });
  });

  it('asks before removing an account', async () => {
    accounts = [ACCOUNT];
    const { fixture, root } = await render();
    root.querySelector<HTMLButtonElement>('[aria-label="Remove me@club.example.net"]')!.click();
    await fixture.whenStable();
    expect(bridge.callsOf('mail_remove_account')).toEqual([]);
    const confirm = root.querySelector<HTMLButtonElement>('.confirm')!;
    expect(confirm.textContent).toContain('Remove?');
    confirm.click();
    await settle();
    expect(bridge.callsOf('mail_remove_account')).toEqual([{ accountId: 'a1' }]);
  });
});

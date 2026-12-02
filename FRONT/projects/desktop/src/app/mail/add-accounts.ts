import { ChangeDetectionStrategy, Component, computed, inject, OnInit, output, signal } from '@angular/core';
import { Badge, Icon, ToastService } from '@tab/ui';

import { I18n, MessageKey, TPipe } from '../i18n';
import { accountBadge } from './account-status';
import { MailAccounts } from './mail-accounts';
import { MailCapabilities, MicrosoftSignIn, PresetDto, ServerDto, ServerSecurity, WindowsAccountDto } from './mail-dto';
import { MailStore } from './mail-store';
import { Account } from './models';

type FormKind = 'gmail' | 'other' | 'microsoft';

/** What is running: an IMAP login test, or the Microsoft sign-in in the browser or Windows. */
type Pending =
  | { readonly kind: 'testing'; readonly email: string }
  | { readonly kind: 'browser' }
  | { readonly kind: 'windows' };

const DEFAULT_IMAP: ServerDto = { host: '', port: 993, security: 'tls' };
const DEFAULT_SMTP: ServerDto = { host: '', port: 465, security: 'tls' };

export const SECURITY_OPTIONS: readonly { readonly id: ServerSecurity; readonly label: string }[] = [
  { id: 'tls', label: 'TLS' },
  { id: 'starttls', label: 'STARTTLS' },
  { id: 'none', label: 'None' },
];

/** Localized setup notes of the known presets; other notes are shown as Rust words them. */
const PRESET_NOTES: Readonly<Record<string, MessageKey>> = {
  gmail: 'mail.accounts.note.gmail',
  yahoo: 'mail.accounts.note.yahoo',
  icloud: 'mail.accounts.note.icloud',
  fastmail: 'mail.accounts.note.fastmail',
  gmx: 'mail.accounts.note.gmx',
  zoho: 'mail.accounts.note.zoho',
  aol: 'mail.accounts.note.aol',
};

function domainOf(email: string): string {
  const at = email.lastIndexOf('@');
  return at >= 0 ? email.slice(at + 1).trim().toLowerCase() : '';
}

/** "mail.example.com" → "Example". */
function labelFromDomain(domain: string): string {
  const parts = domain.split('.').filter(Boolean);
  const name = parts.length >= 2 ? parts[parts.length - 2]! : (parts[0] ?? '');
  return name ? name.charAt(0).toUpperCase() + name.slice(1) : 'Mail';
}

/**
 * "Add your mail accounts" (design/mockups/app-signin.html, step 2): provider buttons, the
 * login form for Gmail or any IMAP/SMTP server, and the accounts already connected.
 */
@Component({
  selector: 'tab-add-accounts',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Badge, Icon, TPipe],
  host: { class: 'glass', role: 'region', 'aria-labelledby': 'aa-title' },
  templateUrl: './add-accounts.html',
  styleUrl: './add-accounts.css',
})
export class AddAccounts implements OnInit {
  private readonly service = inject(MailAccounts);
  protected readonly store = inject(MailStore);
  private readonly toasts = inject(ToastService);
  private readonly i18n = inject(I18n);
  /** The user is finished adding accounts. */
  readonly done = output<void>();

  protected readonly securityOptions = SECURITY_OPTIONS;
  protected readonly badge = (account: Account) => accountBadge(account, this.i18n);
  protected readonly caps = signal<MailCapabilities>({ microsoftAvailable: false, windowsAccountsAvailable: false, presets: [] });
  /** Microsoft accounts connected to Windows, shown as choices under Microsoft. */
  protected readonly windowsAccounts = signal<readonly WindowsAccountDto[]>([]);
  protected readonly gmail = computed(() => this.caps().presets.find((p) => p.id === 'gmail') ?? null);
  protected readonly form = signal<FormKind | null>(null);
  protected readonly pending = signal<Pending | null>(null);
  protected readonly confirmRemove = signal<string | null>(null);
  protected readonly error = signal('');

  protected readonly email = signal('');
  protected readonly displayName = signal('');
  protected readonly label = signal('');
  protected readonly username = signal('');
  protected readonly password = signal('');
  protected readonly imap = signal<ServerDto>(DEFAULT_IMAP);
  protected readonly smtp = signal<ServerDto>(DEFAULT_SMTP);
  /** The user changed the servers by hand: typing the address no longer overwrites them. */
  private serversEdited = false;

  /** The preset the form uses: Gmail's, or the one matching the typed address's domain. */
  protected readonly preset = computed<PresetDto | null>(() => {
    if (this.form() === 'gmail') return this.gmail();
    const domain = domainOf(this.email());
    return domain ? (this.caps().presets.find((p) => p.domains.includes(domain)) ?? null) : null;
  });
  /** The preset's setup note in the active language, or `null`. */
  protected readonly note = computed(() => {
    const preset = this.preset();
    if (!preset?.note) return null;
    const key = PRESET_NOTES[preset.id];
    return key ? this.i18n.t(key) : preset.note;
  });
  /** The incoming and outgoing server fields of the "Other" form, with their labels. */
  protected readonly servers = computed(() => [
    {
      id: 'imap',
      title: 'mail.accounts.incoming',
      server: 'mail.accounts.incoming.server',
      port: 'mail.accounts.incoming.port',
      security: 'mail.accounts.incoming.security',
      value: this.imap(),
    },
    {
      id: 'smtp',
      title: 'mail.accounts.outgoing',
      server: 'mail.accounts.outgoing.server',
      port: 'mail.accounts.outgoing.port',
      security: 'mail.accounts.outgoing.security',
      value: this.smtp(),
    },
  ] as const);
  protected readonly labelPlaceholder = computed(
    () => this.preset()?.label ?? labelFromDomain(domainOf(this.email())),
  );

  async ngOnInit(): Promise<void> {
    try {
      this.caps.set(await this.service.capabilities());
    } catch (error) {
      this.toasts.show(this.i18n.t('mail.accounts.providersFailed', { error: this.i18n.error(error) }));
    }
  }

  protected value(event: Event): string {
    return (event.target as HTMLInputElement).value;
  }

  protected open(kind: FormKind): void {
    if (this.pending()) return;
    this.form.set(kind);
    this.error.set('');
    this.serversEdited = false;
    this.email.set('');
    this.displayName.set('');
    this.label.set('');
    this.username.set('');
    this.password.set('');
    this.imap.set(DEFAULT_IMAP);
    this.smtp.set(DEFAULT_SMTP);
  }

  protected closeForm(): void {
    this.form.set(null);
    this.password.set('');
    this.error.set('');
  }

  protected setEmail(email: string): void {
    this.email.set(email);
    this.error.set('');
    const preset = this.preset();
    if (this.form() === 'other' && preset && !this.serversEdited) {
      this.imap.set(preset.imap);
      this.smtp.set(preset.smtp);
    }
  }

  protected setServer(which: 'imap' | 'smtp', field: keyof ServerDto, raw: string): void {
    this.serversEdited = true;
    const target = which === 'imap' ? this.imap : this.smtp;
    target.update((s) => ({ ...s, [field]: field === 'port' ? Number(raw) : raw }));
  }

  private validate(): string {
    const email = this.email().trim();
    const t = (key: MessageKey) => this.i18n.t(key);
    if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) return t('mail.accounts.error.email');
    if (!this.password()) return t('mail.accounts.error.password');
    if (this.form() === 'other') {
      const imap = this.imap();
      if (!imap.host.trim()) return t('mail.accounts.error.imap');
      const ports = [imap.port, ...(this.smtp().host.trim() ? [this.smtp().port] : [])];
      if (ports.some((p) => !Number.isInteger(p) || p < 1 || p > 65535)) return t('mail.accounts.error.ports');
    }
    return '';
  }

  protected async connect(): Promise<void> {
    const problem = this.validate();
    if (problem) {
      this.error.set(problem);
      return;
    }
    const kind = this.form();
    const preset = this.preset();
    const email = this.email().trim();
    const smtp = this.smtp();
    const input = {
      email,
      displayName: this.displayName().trim(),
      label: this.label().trim() || this.labelPlaceholder(),
      username: (kind === 'other' && this.username().trim()) || email,
      password: this.password(),
      imap: kind === 'gmail' && preset ? preset.imap : { ...this.imap(), host: this.imap().host.trim() },
      smtp: kind === 'gmail' && preset ? preset.smtp : smtp.host.trim() ? { ...smtp, host: smtp.host.trim() } : null,
      presetId: preset?.id ?? null,
    };
    this.pending.set({ kind: 'testing', email });
    const request = this.service.addImap(input);
    // The password is not kept in the UI once handed over.
    this.password.set('');
    this.form.set(null);
    try {
      const account = await request;
      this.toasts.show(this.i18n.t('mail.accounts.connected', { email: account.email }));
    } catch (error) {
      this.form.set(kind);
      this.error.set(this.i18n.error(error));
    } finally {
      this.pending.set(null);
    }
  }

  /**
   * Microsoft: with Windows sign-in available, offers the accounts connected to Windows, the
   * Windows dialog for a personal account and the browser; otherwise opens the browser directly.
   */
  protected async openMicrosoft(): Promise<void> {
    if (this.pending()) return;
    if (!this.caps().windowsAccountsAvailable) {
      await this.addMicrosoft({ kind: 'browser' });
      return;
    }
    this.error.set('');
    try {
      this.windowsAccounts.set(await this.service.windowsAccounts());
    } catch {
      this.windowsAccounts.set([]);
    }
    this.form.set('microsoft');
  }

  protected async addMicrosoft(how: MicrosoftSignIn): Promise<void> {
    if (this.pending()) return;
    this.form.set(null);
    this.pending.set({ kind: how.kind === 'browser' ? 'browser' : 'windows' });
    // Windows may fail (e.g. error 0x80048820 for some personal accounts): the engine then
    // continues in the browser, which the user can cancel like any browser sign-in.
    const unlisten =
      how.kind === 'browser'
        ? null
        : await this.service.onSignInFallback(() => {
            this.pending.set({ kind: 'browser' });
            this.toasts.show(this.i18n.t('mail.accounts.windows.fallback'));
          });
    try {
      const account = await this.service.addMicrosoft(how);
      this.toasts.show(this.i18n.t('mail.accounts.connected', { email: account.email }));
    } catch (error) {
      this.toasts.show(this.i18n.error(error));
    } finally {
      unlisten?.();
      this.pending.set(null);
    }
  }

  protected async cancelSignIn(): Promise<void> {
    try {
      await this.service.cancelSignIn();
    } catch (error) {
      this.toasts.show(this.i18n.error(error));
    }
  }

  /** First click asks ("Remove?"), the second removes. */
  protected async remove(account: Account): Promise<void> {
    if (this.confirmRemove() !== account.id) {
      this.confirmRemove.set(account.id);
      return;
    }
    this.confirmRemove.set(null);
    try {
      await this.service.remove(account.id);
      this.toasts.show(this.i18n.t('mail.accounts.removed', { email: account.email }));
    } catch (error) {
      this.toasts.show(this.i18n.t('mail.accounts.removeFailed', { email: account.email, error: this.i18n.error(error) }));
    }
  }

  protected cancelRemove(id: string): void {
    if (this.confirmRemove() === id) this.confirmRemove.set(null);
  }
}

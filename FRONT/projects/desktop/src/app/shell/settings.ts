import {
  ChangeDetectionStrategy,
  Component,
  computed,
  inject,
  OnInit,
  output,
  signal,
  WritableSignal,
} from '@angular/core';
import { Badge, Icon, ToastService } from '@tab/ui';

import { CalendarView } from '../calendar/calendar-view';
import { isValidTimeZone, systemTimeZone } from '../calendar/tz';
import { DesktopBridge, StatsInfo } from '../desktop-bridge';
import {
  I18n,
  Language,
  LANGUAGE_NAMES,
  LanguagePreference,
  LANGUAGES,
  LOCALES,
  MessageKey,
  TPipe,
} from '../i18n';
import { accountBadge } from '../mail/account-status';
import { MailAccounts } from '../mail/mail-accounts';
import { MailActions } from '../mail/mail-actions';
import { MailStore } from '../mail/mail-store';
import { SignatureSettings } from '../mail/signatures/signature-settings';
import { Account, isFlaggedBySecurity, TrustedSender } from '../mail/models';
import { Vault } from '../vault/vault';
import {
  Accent,
  ACCENTS,
  Appearance,
  BACKGROUND_VARIANTS,
  BackgroundVariant,
  Density,
  INTENSITY_RANGE,
  PANEL_OPACITY_RANGE,
} from './appearance';
import { MailNotifications } from './mail-notifications.service';
import { SecurityLevel, ShellState } from './shell-state';
import { UpdateService } from './update.service';

interface TrustedRow {
  readonly key: string;
  readonly sender: TrustedSender;
  readonly account: Account | undefined;
}

/** Settings page: accounts, app lock, security level (with trusted senders) and appearance. */
@Component({
  selector: 'tab-settings',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Badge, Icon, SignatureSettings, TPipe],
  host: { role: 'region', '[attr.aria-label]': 'regionLabel()' },
  templateUrl: './settings.html',
  styleUrl: './settings.css',
})
export class Settings implements OnInit {
  private readonly bridge = inject(DesktopBridge);
  /** The running app's version, shown at the foot of the page. */
  private readonly updates = inject(UpdateService);
  protected readonly appVersion = computed(() => this.updates.status()?.current ?? null);
  protected readonly stats = signal<StatsInfo | null>(null);
  protected readonly privacyUrl = signal<string | null>(null);

  protected readonly store = inject(MailStore);
  protected readonly notifications = inject(MailNotifications);
  private readonly mailAccounts = inject(MailAccounts);
  protected readonly badge = accountBadge;
  /** Account whose remove button was clicked once ("Remove?"). */
  protected readonly confirmRemove = signal<string | null>(null);
  private readonly mailActions = inject(MailActions);
  /** Trusted senders with their account, by account then address. */
  protected readonly trustedRows = computed<TrustedRow[]>(() => {
    const accounts = this.store.accounts();
    return this.store
      .trustedSenders()
      .map((sender) => ({
        key: `${sender.accountId}|${sender.address}`,
        sender,
        account: accounts.find((a) => a.id === sender.accountId),
      }))
      .sort(
        (a, b) =>
          (a.account?.label ?? '').localeCompare(b.account?.label ?? '') ||
          a.sender.address.localeCompare(b.sender.address),
      );
  });
  /** Trusted sender whose remove button was clicked once ("Stop trusting?"). */
  protected readonly confirmUntrust = signal<string | null>(null);
  protected readonly vault = inject(Vault);
  protected readonly appearance = inject(Appearance);
  protected readonly shell = inject(ShellState);
  private readonly toasts = inject(ToastService);
  protected readonly calendar = inject(CalendarView);
  protected readonly zones = computed(() => [
    ...new Set([
      this.calendar.displayTz(),
      systemTimeZone(),
      'UTC',
      'Europe/London',
      'Europe/Madrid',
      'Europe/Berlin',
      'America/New_York',
      'America/Los_Angeles',
      'Asia/Tokyo',
      'Australia/Sydney',
    ]),
  ]);
  readonly back = output<void>();
  readonly lock = output<void>();

  protected readonly accents = ACCENTS;
  protected readonly backgrounds = BACKGROUND_VARIANTS;
  protected readonly intensityRange = INTENSITY_RANGE;
  protected readonly opacityRange = PANEL_OPACITY_RANGE;
  protected readonly levels: { id: SecurityLevel; title: MessageKey; text: MessageKey }[] = [
    { id: 'relaxed', title: 'settings.level.relaxed', text: 'settings.level.relaxedText' },
    { id: 'balanced', title: 'settings.level.balanced', text: 'settings.level.balancedText' },
    { id: 'strict', title: 'settings.level.strict', text: 'settings.level.strictText' },
  ];
  protected readonly densities: { id: Density; title: MessageKey; text: MessageKey }[] = [
    {
      id: 'comfortable',
      title: 'settings.density.comfortable',
      text: 'settings.density.comfortableText',
    },
    { id: 'compact', title: 'settings.density.compact', text: 'settings.density.compactText' },
  ];
  protected readonly i18n = inject(I18n);
  protected readonly regionLabel = computed(() => this.i18n.t('settings.title'));
  protected readonly languages = LANGUAGES;
  protected readonly languageNames = LANGUAGE_NAMES;

  protected setLevel(level: SecurityLevel): void {
    this.shell.securityLevel.set(level);
    if (level === 'strict') {
      const suspicious = this.store
        .messages()
        .filter(
          (m) =>
            m.folder === 'inbox' && isFlaggedBySecurity(m) && m.security?.verdict === 'suspicious',
        )
        .map((m) => m.id);
      if (suspicious.length) this.store.move(suspicious, 'spam');
    }
    this.toasts.show(
      this.i18n.t('toast.securityLevel', { l: this.i18n.t(`settings.level.${level}`) }),
    );
  }

  protected setDoNotDisturb(event: Event): void {
    void this.notifications.setDoNotDisturb((event.target as HTMLInputElement).checked);
  }

  protected setAccountNotifications(accountId: string, event: Event): void {
    void this.notifications.setAccount(accountId, (event.target as HTMLInputElement).checked);
  }

  protected setAccent(accent: Accent): void {
    this.appearance.accent.set(accent);
  }

  protected setDensity(density: Density): void {
    this.appearance.density.set(density);
    this.toasts.show(
      this.i18n.t('toast.density', { d: this.i18n.t(`settings.density.${density}`) }),
    );
  }

  protected setGlow(event: Event): void {
    this.appearance.glow.set(Number((event.target as HTMLInputElement).value));
  }

  protected setMotion(event: Event): void {
    this.appearance.motion.set((event.target as HTMLInputElement).checked);
  }

  protected setFlag(setting: WritableSignal<boolean>, event: Event): void {
    setting.set((event.target as HTMLInputElement).checked);
  }

  /** A slider: the value is already within the input's min/max. */
  protected setRange(setting: WritableSignal<number>, event: Event): void {
    const value = Number((event.target as HTMLInputElement).value);
    if (Number.isFinite(value)) setting.set(value);
  }

  protected backgroundLabel(variant: BackgroundVariant): MessageKey {
    return `settings.background.${variant}`;
  }

  async ngOnInit(): Promise<void> {
    try {
      this.stats.set(await this.bridge.statsInfo());
    } catch {
      this.stats.set(null);
    }
    try {
      this.privacyUrl.set(await this.bridge.privacyPolicyUrl());
    } catch {
      this.privacyUrl.set(null);
    }
  }

  protected async openPrivacyPolicy(): Promise<void> {
    try {
      await this.bridge.openPrivacyPolicy();
    } catch {
      this.toasts.show(this.i18n.t('toast.browserFailed'));
    }
  }

  protected statsTooltip(fields: readonly string[]): string {
    return this.i18n.t('settings.statsSent', { f: fields.join('; ') });
  }

  protected async setStats(event: Event): Promise<void> {
    const enabled = (event.target as HTMLInputElement).checked;
    this.stats.set(await this.bridge.setStatsEnabled(enabled));
    this.toasts.show(this.i18n.t(enabled ? 'toast.statsOn' : 'toast.statsOff'));
  }

  protected setTimeZone(event: Event): void {
    const zone = (event.target as HTMLSelectElement).value;
    if (isValidTimeZone(zone)) this.calendar.displayTz.set(zone);
  }

  protected addAccount(): void {
    this.shell.settingsOpen.set(false);
    this.shell.addingAccount.set(true);
  }

  /** First click asks ("Remove?"), the second removes. */
  protected async removeAccount(account: Account): Promise<void> {
    if (this.confirmRemove() !== account.id) {
      this.confirmRemove.set(account.id);
      return;
    }
    this.confirmRemove.set(null);
    try {
      await this.mailAccounts.remove(account.id);
      this.toasts.show(this.i18n.t('toast.accountRemoved', { a: account.email }));
    } catch (error) {
      this.toasts.show(
        this.i18n.t('toast.accountRemoveFailed', { a: account.email, e: this.i18n.error(error) }),
      );
    }
  }

  protected cancelRemove(id: string): void {
    if (this.confirmRemove() === id) this.confirmRemove.set(null);
  }

  /** First click asks ("Stop trusting?"), the second stops trusting (with Undo). */
  protected untrust(row: TrustedRow): void {
    if (this.confirmUntrust() !== row.key) {
      this.confirmUntrust.set(row.key);
      return;
    }
    this.confirmUntrust.set(null);
    this.mailActions.untrustAddress(row.sender.accountId, row.sender.address);
  }

  protected cancelUntrust(key: string): void {
    if (this.confirmUntrust() === key) this.confirmUntrust.set(null);
  }

  protected setLanguage(preference: LanguagePreference): void {
    this.i18n.setPreference(preference);
  }

  /** The sample of each option ("Dates like Thu 5 Mar, 14:30") is in that option's own language. */
  protected languageSample(language: Language): string {
    const sample = new Date(2026, 2, 5, 14, 30).toLocaleString(LOCALES[language], {
      weekday: 'short',
      day: 'numeric',
      month: 'short',
      hour: '2-digit',
      minute: '2-digit',
    });
    return language === 'es' ? `Fechas como ${sample}` : `Dates like ${sample}`;
  }

  protected accentLabel(accent: Accent): MessageKey {
    return `settings.accent.${accent}`;
  }

  protected swatch(colors: readonly [string, string]): string {
    return `linear-gradient(135deg, ${colors[0]} 50%, ${colors[1]} 50%)`;
  }
}

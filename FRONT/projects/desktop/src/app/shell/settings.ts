import { ChangeDetectionStrategy, Component, computed, inject, OnInit, output, signal } from '@angular/core';
import { Badge, Icon, ToastService } from '@tab/ui';

import { CalendarView } from '../calendar/calendar-view';
import { isValidTimeZone, systemTimeZone } from '../calendar/tz';
import { DesktopBridge, StatsInfo } from '../desktop-bridge';
import { MailStore } from '../mail/mail-store';
import { isFlaggedBySecurity } from '../mail/models';
import { Vault } from '../vault/vault';
import { Accent, ACCENTS, Appearance, Density } from './appearance';
import { SecurityLevel, ShellState } from './shell-state';

/** Settings page: accounts, vault, security level and appearance. */
@Component({
  selector: 'tab-settings',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Badge, Icon],
  host: { class: 'glass', role: 'region', 'aria-label': 'Settings' },
  templateUrl: './settings.html',
  styleUrl: './settings.css',
})
export class Settings implements OnInit {
  private readonly bridge = inject(DesktopBridge);
  protected readonly stats = signal<StatsInfo | null>(null);
  protected readonly privacyUrl = signal<string | null>(null);

  protected readonly store = inject(MailStore);
  protected readonly vault = inject(Vault);
  protected readonly appearance = inject(Appearance);
  protected readonly shell = inject(ShellState);
  private readonly toasts = inject(ToastService);
  protected readonly calendar = inject(CalendarView);
  protected readonly zones = computed(() =>
    [...new Set([this.calendar.displayTz(), systemTimeZone(), 'UTC', 'Europe/London', 'Europe/Madrid', 'Europe/Berlin', 'America/New_York', 'America/Los_Angeles', 'Asia/Tokyo', 'Australia/Sydney'])],
  );
  readonly back = output<void>();
  readonly lock = output<void>();

  protected readonly accents = ACCENTS;
  protected readonly levels: { id: SecurityLevel; title: string; text: string }[] = [
    { id: 'relaxed', title: 'Relaxed', text: 'Load images from verified senders automatically.' },
    { id: 'balanced', title: 'Balanced', text: 'Block images and risky links; you decide per message.' },
    { id: 'strict', title: 'Strict', text: 'Images always blocked; suspicious mail goes straight to Spam.' },
  ];
  protected readonly densities: { id: Density; title: string; text: string }[] = [
    { id: 'comfortable', title: 'Comfortable', text: 'Avatar, sender, subject and preview.' },
    { id: 'compact', title: 'Compact', text: 'Sender and subject only — more cards on screen.' },
  ];

  protected setLevel(level: SecurityLevel): void {
    this.shell.securityLevel.set(level);
    if (level === 'strict') {
      const suspicious = this.store
        .messages()
        .filter((m) => m.folder === 'inbox' && isFlaggedBySecurity(m) && m.security?.verdict === 'suspicious')
        .map((m) => m.id);
      if (suspicious.length) this.store.move(suspicious, 'spam');
    }
    this.toasts.show(`Security level: ${level}`);
  }

  protected setAccent(accent: Accent): void {
    this.appearance.accent.set(accent);
  }

  protected setDensity(density: Density): void {
    this.appearance.density.set(density);
    this.toasts.show(`Density: ${density}`);
  }

  protected setGlow(event: Event): void {
    this.appearance.glow.set(Number((event.target as HTMLInputElement).value));
  }

  protected setDrift(event: Event): void {
    this.appearance.starDrift.set((event.target as HTMLInputElement).checked);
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
      this.toasts.show('Could not open the browser');
    }
  }

  protected statsTooltip(fields: readonly string[]): string {
    return 'Sent: ' + fields.join('; ');
  }

  protected async setStats(event: Event): Promise<void> {
    const enabled = (event.target as HTMLInputElement).checked;
    this.stats.set(await this.bridge.setStatsEnabled(enabled));
    this.toasts.show(enabled ? 'Usage statistics on' : 'Usage statistics off — nothing more is sent');
  }

  protected setTimeZone(event: Event): void {
    const zone = (event.target as HTMLSelectElement).value;
    if (isValidTimeZone(zone)) this.calendar.displayTz.set(zone);
  }

  protected addAccount(): void {
    this.toasts.show('Adding accounts arrives with the sync engine');
  }

  protected swatch(colors: readonly [string, string]): string {
    return `linear-gradient(135deg, ${colors[0]} 50%, ${colors[1]} 50%)`;
  }

}

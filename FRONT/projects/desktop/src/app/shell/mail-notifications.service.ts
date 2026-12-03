import { computed, DestroyRef, effect, inject, Injectable, signal, untracked } from '@angular/core';

import { I18n } from '../i18n';
import { MailboxView } from '../mail/mailbox-view';
import { MailStore } from '../mail/mail-store';
import { TauriBridge, Unlisten } from '../tauri-bridge';
import { ShellState } from './shell-state';

/** Mirrors `notify::SettingsDto` (Rust). */
export interface NotificationSettings {
  readonly doNotDisturb: boolean;
  /** Accounts whose new mail is not announced (every other account is). */
  readonly mutedAccounts: readonly string[];
}

/** A message notification was clicked. */
export const OPEN_MESSAGE_EVENT = 'mail://open-message';
/** A summary notification was clicked. */
export const OPEN_INBOX_EVENT = 'mail://open-inbox';

/**
 * New-mail notifications (shown by the Rust side): their settings, what the UI tells Rust about
 * the inboxes on screen (so a watched inbox stays quiet) and its language, and what clicking a
 * notification opens.
 */
@Injectable({ providedIn: 'root' })
export class MailNotifications {
  private readonly bridge = inject(TauriBridge);
  private readonly view = inject(MailboxView);
  private readonly store = inject(MailStore);
  private readonly shell = inject(ShellState);
  private readonly i18n = inject(I18n);

  /** `null` until loaded, or outside the desktop app. */
  readonly settings = signal<NotificationSettings | null>(null);
  /** A clicked message not in the list yet (it arrives with the next reload). */
  private readonly pending = signal<string | null>(null);

  /** Account ids whose inbox is on screen. */
  private readonly watchedInboxes = computed<readonly string[]>(() => {
    if (
      this.shell.module() !== 'mail' ||
      this.shell.settingsOpen() ||
      this.view.folder() !== 'inbox'
    )
      return [];
    const scope = this.view.scope();
    return scope === 'all' ? this.store.accounts().map((a) => a.id) : [scope];
  });

  constructor() {
    const unlisten: Unlisten[] = [];
    let destroyed = false;
    inject(DestroyRef).onDestroy(() => {
      destroyed = true;
      unlisten.forEach((u) => u());
    });
    const keep = (u: Unlisten) => (destroyed ? u() : unlisten.push(u));
    void this.bridge
      .listen<{ accountId: string; messageId: string }>(OPEN_MESSAGE_EVENT, (p) =>
        this.openMessage(p.messageId),
      )
      .then(keep, () => undefined);
    void this.bridge
      .listen<{ accountId: string }>(OPEN_INBOX_EVENT, (p) => this.openInbox(p.accountId))
      .then(keep, () => undefined);
    void this.bridge.invoke<NotificationSettings>('notifications_settings').then(
      (s) => this.settings.set(s ?? null),
      () => undefined,
    );

    effect(() => {
      const inboxes = this.watchedInboxes();
      const language = this.i18n.language();
      untracked(
        () =>
          void this.bridge
            .invoke('notifications_view', { inboxes, language })
            .catch(() => undefined),
      );
    });

    // A clicked message that was not listed yet opens once it is.
    effect(() => {
      const id = this.pending();
      if (!id || !this.store.messages().some((m) => m.id === id)) return;
      untracked(() => {
        this.pending.set(null);
        this.view.goTo(id);
      });
    });
  }

  enabledFor(accountId: string): boolean {
    return !(this.settings()?.mutedAccounts ?? []).includes(accountId);
  }

  async setDoNotDisturb(enabled: boolean): Promise<void> {
    await this.apply('notifications_set_do_not_disturb', { enabled });
  }

  async setAccount(accountId: string, enabled: boolean): Promise<void> {
    await this.apply('notifications_set_account', { accountId, enabled });
  }

  private async apply(command: string, args: Record<string, unknown>): Promise<void> {
    try {
      const next = await this.bridge.invoke<NotificationSettings>(command, args);
      if (next) this.settings.set(next);
    } catch {
      // Unchanged on the Rust side: the switches keep showing what it has.
    }
  }

  private showMail(): void {
    this.shell.module.set('mail');
    this.shell.settingsOpen.set(false);
  }

  private openMessage(id: string): void {
    if (typeof id !== 'string' || !id) return;
    this.showMail();
    if (this.store.messages().some((m) => m.id === id)) this.view.goTo(id);
    else this.pending.set(id);
  }

  private openInbox(accountId: string): void {
    if (typeof accountId !== 'string') return;
    this.showMail();
    const known = this.store.accounts().some((a) => a.id === accountId);
    this.view.navigate(known ? accountId : 'all', 'inbox');
  }
}

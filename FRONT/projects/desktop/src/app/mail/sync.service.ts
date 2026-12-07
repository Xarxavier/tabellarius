import { computed, inject, Injectable, signal } from '@angular/core';
import { ToastService } from '@tab/ui';

import { I18n } from '../i18n';
import { Vault } from '../vault/vault';
import { AccountSyncProgress, CLOCK, MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';
import { isFlaggedBySecurity, isRoleFolder } from './models';

/**
 * Runs syncs and exposes their progress. The title-bar pill shows every sync; the full overlay
 * (`blocking`) only covers the app while there is no mail to show yet.
 */
@Injectable({ providedIn: 'root' })
export class SyncService {
  private readonly store = inject(MailStore);
  private readonly vault = inject(Vault);
  private readonly view = inject(MailboxView);
  private readonly toasts = inject(ToastService);
  private readonly now = inject(CLOCK);
  private readonly i18n = inject(I18n);
  private firstSyncDone = false;

  readonly syncing = signal(false);
  /**
   * The sync running has nothing to show behind it yet (first run, or an account added whose
   * mail was never synced): the overlay covers the app. Any other sync runs in the background
   * with the cached mail on screen and usable.
   */
  readonly blocking = signal(false);
  readonly progress = signal<readonly AccountSyncProgress[]>([]);
  readonly lastSyncedAt = signal<Date | null>(null);
  readonly overall = computed(() => {
    const list = this.progress();
    return list.length ? list.reduce((sum, p) => sum + p.fraction, 0) / list.length : 0;
  });

  async start(): Promise<void> {
    if (this.syncing()) return;
    if (this.vault.state() === 'locked') {
      this.toasts.show(this.i18n.t('mail.toast.unlockToSync'));
      return;
    }
    if (!this.store.accounts().length) {
      this.toasts.show(this.i18n.t('mail.toast.addAccountToSync'));
      return;
    }
    this.syncing.set(true);
    this.blocking.set(this.nothingToShow());
    this.progress.set([]);
    try {
      const { added } = await this.store.sync((p) => this.progress.set(p));
      // Custom folders are not part of the regular sync: the open one syncs with it.
      const open = this.view.folder();
      if (!isRoleFolder(open)) await this.store.openFolder(open);
      this.lastSyncedAt.set(this.now());
      if (!this.firstSyncDone) {
        this.firstSyncDone = true;
        this.openMostUrgent();
      }
      this.toasts.show(
        added ? this.i18n.t('mail.toast.newMessages', { n: added }) : this.i18n.t('mail.toast.upToDate'),
      );
    } catch (error) {
      this.toasts.show(this.i18n.t('mail.toast.syncFailed', { error: this.i18n.error(error) }));
    } finally {
      this.syncing.set(false);
      this.blocking.set(false);
    }
  }

  /** No cached mail at all, or an account with no mail whose folders never synced. */
  private nothingToShow(): boolean {
    const messages = this.store.messages();
    if (!messages.length) return true;
    const withMail = new Set(messages.map((m) => m.accountId));
    const folders = this.store.folders();
    return this.store
      .accounts()
      .some((a) => !withMail.has(a.id) && !folders.some((f) => f.accountId === a.id && f.synced));
  }

  /** After the first sync, open what needs attention: the newest flagged inbox message. */
  private openMostUrgent(): void {
    if (this.view.selectedId()) return;
    const flagged = this.store
      .messages()
      .filter((m) => m.folder === 'inbox' && isFlaggedBySecurity(m) && m.security?.verdict === 'suspicious')
      .sort((a, b) => b.date.getTime() - a.date.getTime())[0];
    if (flagged && this.view.folder() === 'inbox') this.view.select(flagged.id);
  }
}

import { inject, Injectable } from '@angular/core';
import { ToastService } from '@tab/ui';

import { I18n } from '../i18n';
import { MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';
import { folderName } from './mail-queries';
import { FolderKey, Message } from './models';

/** User actions on messages: store change + selection upkeep + toast with undo. */
@Injectable({ providedIn: 'root' })
export class MailActions {
  private readonly store = inject(MailStore);
  private readonly view = inject(MailboxView);
  private readonly toasts = inject(ToastService);
  private readonly i18n = inject(I18n);

  /** Read-only accounts: says why and refuses (true). */
  private refused(ids: readonly string[]): boolean {
    const account = this.store.readOnlyAccount(ids);
    if (account) this.toasts.show(this.i18n.t('mail.toast.readOnly', { email: account.email }));
    return !!account;
  }

  move(ids: readonly string[], target: FolderKey): void {
    if (!ids.length || this.refused(ids)) return;
    let result = { undo: () => undefined as void, deletedPermanently: 0 };
    this.view.selectNeighbourAfterRemoving(ids, () => {
      result = this.store.move(ids, target);
    });
    const n = ids.length;
    this.toasts.show(
      result.deletedPermanently
        ? this.i18n.t('mail.toast.deletedPermanently', { n })
        : this.i18n.t('mail.toast.movedTo', {
            n,
            folder: folderName(target, this.store.folders(), (key) => this.i18n.t(key)),
          }),
      result.undo,
    );
  }

  archive(ids: readonly string[]): void {
    this.move(ids, 'archive');
  }

  delete(ids: readonly string[]): void {
    this.move(ids, 'trash');
  }

  markRead(ids: readonly string[]): void {
    if (!ids.length || this.refused(ids)) return;
    const undo = this.store.markRead(ids, true);
    this.view.clearChecked();
    this.toasts.show(this.i18n.t('mail.toast.markedRead', { n: ids.length }), undo);
  }

  markUnread(id: string): void {
    if (this.refused([id])) return;
    this.store.markRead([id], false);
    this.view.selectedId.set(null);
    this.toasts.show(this.i18n.t('mail.toast.markedUnread'));
  }

  toggleFlag(id: string): void {
    if (this.refused([id])) return;
    const flagged = this.store.toggleFlag(id);
    this.toasts.show(this.i18n.t(flagged ? 'mail.toast.flagged' : 'mail.toast.flagRemoved'));
  }

  /** Trusts the message's From address (this account, every message from it); Undo stops trusting it. */
  trust(message: Message): void {
    const undo = this.store.trustSender(message.accountId, message.from.email);
    this.toasts.show(this.i18n.t('mail.toast.trusted', { address: message.from.email }), undo);
  }

  /** Stops trusting the message's From address; Undo trusts it again. */
  untrust(message: Message): void {
    this.untrustAddress(message.accountId, message.from.email);
  }

  untrustAddress(accountId: string, address: string): void {
    const undo = this.store.untrustSender(accountId, address);
    this.toasts.show(this.i18n.t('mail.toast.untrusted', { address }), undo);
  }

  report(): void {
    this.toasts.show(this.i18n.t('mail.toast.reported'));
  }
}

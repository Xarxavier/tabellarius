import { inject, Injectable } from '@angular/core';
import { ToastService } from '@tab/ui';

import { MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';
import { folderLabel, FolderId } from './models';

/** User actions on messages: store change + selection upkeep + toast with undo. */
@Injectable({ providedIn: 'root' })
export class MailActions {
  private readonly store = inject(MailStore);
  private readonly view = inject(MailboxView);
  private readonly toasts = inject(ToastService);

  move(ids: readonly string[], target: FolderId): void {
    if (!ids.length) return;
    let result = { undo: () => undefined as void, deletedPermanently: 0 };
    this.view.selectNeighbourAfterRemoving(ids, () => {
      result = this.store.move(ids, target);
    });
    const n = `${ids.length} ${ids.length === 1 ? 'message' : 'messages'}`;
    this.toasts.show(
      result.deletedPermanently ? `${n} deleted permanently` : `${n} moved to ${folderLabel(target)}`,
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
    if (!ids.length) return;
    const undo = this.store.markRead(ids, true);
    this.view.clearChecked();
    this.toasts.show(`${ids.length} marked as read`, undo);
  }

  markUnread(id: string): void {
    this.store.markRead([id], false);
    this.view.selectedId.set(null);
    this.toasts.show('Marked as unread');
  }

  toggleFlag(id: string): void {
    const flagged = this.store.toggleFlag(id);
    this.toasts.show(flagged ? 'Flagged' : 'Flag removed');
  }

  trust(id: string): void {
    const undo = this.store.setTrusted(id, true);
    this.toasts.show('Sender marked as trusted', undo);
  }

  untrust(id: string): void {
    this.store.setTrusted(id, false);
  }

  report(): void {
    this.toasts.show('Reported as phishing. Thanks — the sender is now blocked for you.');
  }
}

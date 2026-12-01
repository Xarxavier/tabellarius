import { ChangeDetectionStrategy, Component, computed, inject } from '@angular/core';
import { Badge, EmptyState, Icon, ToastService } from '@tab/ui';

import { InviteCard } from '../calendar/invite-card';
import { ShellState } from '../shell/shell-state';
import { Avatar } from '../ui/avatar';
import { ConfusableText } from './confusable-text';
import { MailActions } from './mail-actions';
import { MailBody } from './mail-body';
import { dateGroup, formatListTime } from './mail-queries';
import { CLOCK, MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';
import { bodyToText, folderLabel, isFlaggedBySecurity, Message, previewText } from './models';
import { SecurityHud } from './security-hud';

/** The reading pane ("sheet"): header tools, sender, security HUD, images, body, attachments. */
@Component({
  selector: 'tab-reading-sheet',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Avatar, Badge, ConfusableText, EmptyState, Icon, InviteCard, MailBody, SecurityHud],
  host: { role: 'article', 'aria-label': 'Reading pane' },
  templateUrl: './reading-sheet.html',
  styleUrl: './reading-sheet.css',
})
export class ReadingSheet {
  protected readonly view = inject(MailboxView);
  private readonly store = inject(MailStore);
  protected readonly actions = inject(MailActions);
  private readonly shell = inject(ShellState);
  private readonly toasts = inject(ToastService);
  private readonly now = inject(CLOCK);

  protected readonly message = this.view.selected;
  protected readonly account = computed(() => {
    const m = this.message();
    return m ? this.store.accounts().find((a) => a.id === m.accountId) : undefined;
  });
  protected readonly flagged = computed(() => {
    const m = this.message();
    return !!m && isFlaggedBySecurity(m);
  });
  protected readonly crumb = computed(() => {
    const m = this.message();
    if (!m) return '';
    const now = this.now();
    return `${this.account()?.label ?? ''} · ${folderLabel(m.folder)} · ${dateGroup(m.date, now)} ${formatListTime(m.date, now)}`;
  });
  protected readonly imagesAllowed = computed(() => {
    const m = this.message();
    if (!m) return false;
    return (
      this.view.imagesLoaded().has(m.id) ||
      (this.shell.securityLevel() === 'relaxed' && m.verified && !m.security)
    );
  });
  protected readonly strict = computed(() => this.shell.securityLevel() === 'strict');

  private quote(m: Message): string {
    return `\n\n— On ${formatListTime(m.date, this.now())}, ${m.from.name} wrote:\n> ${previewText(m.body).slice(0, 160)}`;
  }

  protected reply(all: boolean): void {
    const m = this.message();
    if (!m) return;
    this.shell.openCompose({
      title: all ? 'Reply all' : 'Reply',
      accountId: m.accountId,
      to: m.from.email,
      cc: all ? m.cc : '',
      subject: `Re: ${m.subject}`,
      text: this.quote(m),
      flagged: isFlaggedBySecurity(m),
    });
  }

  protected forward(): void {
    const m = this.message();
    if (!m) return;
    this.shell.openCompose({ title: 'Forward', accountId: m.accountId, subject: `Fwd: ${m.subject}`, text: this.quote(m) });
  }

  protected editDraft(): void {
    const m = this.message();
    if (!m) return;
    this.shell.openCompose({
      title: 'Draft',
      accountId: m.accountId,
      to: m.to === '(no recipient)' ? '' : m.to,
      cc: m.cc,
      subject: m.subject === '(no subject)' ? '' : m.subject,
      text: m.draftText ?? bodyToText(m.body),
      draftId: m.id,
    });
  }

  protected download(name: string): void {
    this.toasts.show(`Saved ${name} to Downloads`);
  }
}

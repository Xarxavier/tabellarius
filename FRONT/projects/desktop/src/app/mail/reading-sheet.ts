import { ChangeDetectionStrategy, Component, computed, effect, inject, signal, untracked } from '@angular/core';
import { Badge, EmptyState, Icon, ToastService } from '@tab/ui';

import { InviteCard } from '../calendar/invite-card';
import { I18n, TPipe } from '../i18n';
import { ShellState } from '../shell/shell-state';
import { Avatar } from '../ui/avatar';
import { ConfusableText } from './confusable-text';
import { MailActions } from './mail-actions';
import { MailBody } from './mail-body';
import { MovePicker } from './move-picker';
import { DATE_GROUP_KEYS, dateGroup, folderName, formatListTime } from './mail-queries';
import { CLOCK, MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';
import { Attachment, bodyToText, isFlaggedBySecurity, Message, previewText } from './models';
import { SecurityHud } from './security-hud';

/** The reading pane ("sheet"): header tools, sender, security HUD, images, body, attachments. */
@Component({
  selector: 'tab-reading-sheet',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Avatar, Badge, ConfusableText, EmptyState, Icon, InviteCard, MailBody, MovePicker, SecurityHud, TPipe],
  host: { role: 'article', '[attr.aria-label]': "i18n.t('mail.sheet.region')" },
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
  protected readonly i18n = inject(I18n);

  protected readonly message = this.view.selected;
  /** The "Move to…" picker of the header tools. */
  protected readonly moveOpen = signal(false);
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
    const i18n = this.i18n;
    const folder = folderName(m.folder, this.store.folders(), (key) => i18n.t(key));
    const group = i18n.t(DATE_GROUP_KEYS[dateGroup(m.date, now)]);
    return `${this.account()?.label ?? ''} · ${folder} · ${group} ${formatListTime(m.date, now, i18n.locale())}`;
  });
  /** "To … · Cc … · via …" under the sender. */
  protected readonly recipients = computed(() => {
    const m = this.message();
    if (!m) return '';
    const i18n = this.i18n;
    const account = this.account();
    return [
      i18n.t('mail.sheet.to', { to: m.to }),
      m.cc ? i18n.t('mail.sheet.cc', { cc: m.cc }) : '',
      i18n.t('mail.sheet.via', { account: account?.label ?? '' }),
      account?.kind ?? '',
    ]
      .filter(Boolean)
      .join(' · ');
  });
  protected readonly emptyText = computed(() => this.i18n.parts('mail.sheet.empty.text'));
  protected readonly imagesAllowed = computed(() => {
    const m = this.message();
    if (!m) return false;
    return (
      this.view.imagesLoaded().has(m.id) ||
      (this.shell.securityLevel() === 'relaxed' && m.verified && !m.security)
    );
  });
  protected readonly strict = computed(() => this.shell.securityLevel() === 'strict');

  constructor() {
    // Only the preview is known until the message is opened: fetch the full body.
    effect(() => {
      const m = this.message();
      if (m && m.bodyLoaded === false) untracked(() => void this.store.loadBody(m.id));
    });
  }

  private quote(m: Message): string {
    const line = this.i18n.t('mail.compose.quote', {
      date: formatListTime(m.date, this.now(), this.i18n.locale()),
      name: m.from.name,
    });
    return `\n\n${line}\n> ${previewText(m.body).slice(0, 160)}`;
  }

  // Compose titles are passed as English identifiers; the compose window shows them localized.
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

  protected async download(file: Attachment): Promise<void> {
    const m = this.message();
    if (!m || file.blockedReason) return;
    try {
      const fileName = await this.store.saveAttachment(m.id, file);
      this.toasts.show(this.i18n.t('mail.toast.savedAttachment', { file: fileName }));
    } catch (error) {
      this.toasts.show(this.i18n.t('mail.toast.saveAttachmentFailed', { file: file.name, error: this.i18n.error(error) }));
    }
  }
}

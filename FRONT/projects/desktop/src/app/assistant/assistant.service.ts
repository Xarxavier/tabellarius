import { inject, Injectable, signal } from '@angular/core';

import { I18n, MessageKey, MessageParams } from '../i18n';
import { MailStore } from '../mail/mail-store';
import { isFlaggedBySecurity, Message } from '../mail/models';

export type ConfirmStatus = 'pending' | 'confirmed' | 'cancelled';

/** Words in the feed: what the user typed (`text`), or a catalog message shown in the current language. */
export type FeedText =
  | { readonly text: string; readonly key?: undefined }
  | { readonly key: MessageKey; readonly params?: MessageParams; readonly text?: undefined };

export type FeedItem =
  | ({ readonly kind: 'user' } & FeedText)
  | { readonly kind: 'summary' }
  | ({ readonly kind: 'text' } & FeedText)
  | {
      readonly kind: 'confirm';
      readonly messageId: string;
      readonly status: ConfirmStatus;
    };

/**
 * Assistant conversation (demo). Mail content is untrusted data: the assistant never acts on a
 * flagged message without an explicit confirmation card.
 */
@Injectable({ providedIn: 'root' })
export class AssistantService {
  private readonly store = inject(MailStore);
  private readonly i18n = inject(I18n);
  readonly feed = signal<readonly FeedItem[]>([
    { kind: 'user', key: 'assistant.qAttention' },
    { kind: 'summary' },
  ]);

  private push(...items: FeedItem[]): void {
    this.feed.update((feed) => [...feed, ...items]);
  }

  /** The newest suspicious inbox message, if any. */
  suspiciousTarget(): Message | undefined {
    return this.store
      .messages()
      .filter((m) => m.folder === 'inbox' && isFlaggedBySecurity(m) && m.security?.verdict === 'suspicious')
      .sort((a, b) => b.date.getTime() - a.date.getTime())[0];
  }

  askSummary(): void {
    this.push({ kind: 'user', key: 'assistant.chipSummary' }, { kind: 'summary' });
  }

  askReplyToSuspicious(): void {
    const target = this.suspiciousTarget();
    this.push({ kind: 'user', key: 'assistant.qReply' });
    this.push(
      target
        ? { kind: 'confirm', messageId: target.id, status: 'pending' }
        : { kind: 'text', key: 'assistant.noFlagged' },
    );
  }

  ask(text: string): void {
    const question = text.trim();
    if (!question) return;
    this.push(
      { kind: 'user', text: question },
      { kind: 'text', key: 'assistant.canDo' },
    );
  }

  /** Resolves a confirmation card; confirming only saves a draft, it never sends. */
  resolve(index: number, confirmed: boolean): void {
    const item = this.feed()[index];
    if (item?.kind !== 'confirm' || item.status !== 'pending') return;
    this.feed.update((feed) =>
      feed.map((it, i) => (i === index ? { ...item, status: confirmed ? 'confirmed' : 'cancelled' } : it)),
    );
    const message = this.store.messages().find((m) => m.id === item.messageId);
    if (confirmed && message) {
      this.store.saveDraft({
        accountId: message.accountId,
        to: message.from.email,
        cc: '',
        subject: `Re: ${message.subject}`,
        text: this.i18n.t('assistant.draftText'),
      });
      const account = this.store.accounts().find((a) => a.id === message.accountId);
      this.push({
        kind: 'text',
        key: 'assistant.draftSaved',
        params: { a: account?.label ?? this.i18n.t('assistant.yourAccount') },
      });
    } else {
      this.push({ kind: 'text', key: 'assistant.cancelled' });
    }
  }
}

import { inject, Injectable, signal } from '@angular/core';

import { MailStore } from '../mail/mail-store';
import { isFlaggedBySecurity, Message } from '../mail/models';

export type ConfirmStatus = 'pending' | 'confirmed' | 'cancelled';

export type FeedItem =
  | { readonly kind: 'user'; readonly text: string }
  | { readonly kind: 'summary' }
  | { readonly kind: 'text'; readonly text: string }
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
  readonly feed = signal<readonly FeedItem[]>([
    { kind: 'user', text: 'What needs my attention?' },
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
    this.push({ kind: 'user', text: 'Summarize my inbox' }, { kind: 'summary' });
  }

  askReplyToSuspicious(): void {
    const target = this.suspiciousTarget();
    this.push({ kind: 'user', text: 'Reply to the bank email and ask them to call me.' });
    this.push(
      target
        ? { kind: 'confirm', messageId: target.id, status: 'pending' }
        : { kind: 'text', text: 'There is no flagged message in your inbox to reply to.' },
    );
  }

  ask(text: string): void {
    const question = text.trim();
    if (!question) return;
    this.push(
      { kind: 'user', text: question },
      {
        kind: 'text',
        text: 'For now I can summarize your inbox or show how I ask before acting on suspicious mail. Try the suggestions below.',
      },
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
        text: 'Please call me on my usual number.',
      });
      const account = this.store.accounts().find((a) => a.id === message.accountId);
      this.push({
        kind: 'text',
        text: `Draft saved in ${account?.label ?? 'your account'} › Drafts. It won’t be sent until you open it and press Send.`,
      });
    } else {
      this.push({
        kind: 'text',
        text: 'Cancelled. Nothing was drafted or sent. You can report the message as phishing from the reading pane.',
      });
    }
  }
}

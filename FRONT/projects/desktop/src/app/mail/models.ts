import type { SecurityAssessment } from './security';

export type FolderId = 'inbox' | 'sent' | 'drafts' | 'archive' | 'spam' | 'trash';

export const FOLDERS: readonly { readonly id: FolderId; readonly label: string }[] = [
  { id: 'inbox', label: 'Inbox' },
  { id: 'sent', label: 'Sent' },
  { id: 'drafts', label: 'Drafts' },
  { id: 'archive', label: 'Archive' },
  { id: 'spam', label: 'Spam' },
  { id: 'trash', label: 'Trash' },
];

export function folderLabel(id: FolderId): string {
  return FOLDERS.find((f) => f.id === id)?.label ?? id;
}

/** `all` is the unified view across accounts. */
export type Scope = 'all' | string;

export interface Account {
  readonly id: string;
  readonly label: string;
  readonly email: string;
  /** Provider description, for example "Microsoft 365" or "IMAP". */
  readonly kind: string;
  /** Identity color of the account orb. */
  readonly color: string;
}

export interface Address {
  readonly name: string;
  readonly email: string;
}

export interface Attachment {
  readonly name: string;
  readonly size: string;
  /** Set when the attachment is blocked; explains why. */
  readonly blockedReason?: string;
}

export interface ExternalImage {
  /** Where the image would be loaded from. Never fetched while blocked. */
  readonly source: string;
  readonly variant?: 1 | 2;
}

/**
 * Sanitized message body: plain text structured as paragraphs. Links arrive already disarmed
 * (`blockedLink`). The UI renders this with text interpolation only, never as HTML.
 */
export type BodyInline =
  | { readonly kind: 'text'; readonly text: string }
  | { readonly kind: 'blockedLink'; readonly text: string }
  | { readonly kind: 'lineBreak' };

export interface BodyParagraph {
  readonly inlines: readonly BodyInline[];
}

export type MessageBody = readonly BodyParagraph[];

export interface Message {
  readonly id: string;
  readonly accountId: string;
  readonly folder: FolderId;
  readonly date: Date;
  readonly from: Address;
  readonly to: string;
  readonly cc: string;
  readonly subject: string;
  readonly body: MessageBody;
  /** Original text of a draft, to reopen it in the editor. */
  readonly draftText?: string;
  readonly unread: boolean;
  readonly flagged: boolean;
  /** Sender authenticated (SPF/DKIM/DMARC aligned). */
  readonly verified: boolean;
  readonly needsReply: boolean;
  readonly attachments: readonly Attachment[];
  readonly images: readonly ExternalImage[];
  readonly security: SecurityAssessment | null;
  /**
   * Raw text/calendar part (iCalendar) when the message carries a meeting request. Parsed
   * defensively by the calendar module; never rendered as-is.
   */
  readonly invite?: string;
  /** The user marked the sender as trusted: findings are hidden for this message. */
  readonly trusted: boolean;
}

/** Converts typed text (compose) into a sanitized body. */
export function bodyFromText(text: string): MessageBody {
  const trimmed = text.trim();
  if (!trimmed) return [];
  return trimmed.split(/\n{2,}/).map((block) => ({
    inlines: block.split('\n').flatMap((line, i): BodyInline[] => {
      const text: BodyInline = { kind: 'text', text: line };
      return i === 0 ? [text] : [{ kind: 'lineBreak' }, text];
    }),
  }));
}

/** Plain text of a body: paragraphs separated by a blank line (reopening drafts, quoting). */
export function bodyToText(body: MessageBody): string {
  return body
    .map((p) => p.inlines.map((i) => (i.kind === 'lineBreak' ? '\n' : i.text)).join(''))
    .join('\n\n');
}

/** Single-line plain text, for previews and search. */
export function previewText(body: MessageBody): string {
  return bodyToText(body).replace(/\s+/g, ' ').trim();
}

export function isFlaggedBySecurity(message: Message): boolean {
  return !!message.security && !message.trusted;
}

import type { MessageKey } from '../i18n';
import type { SecurityAssessment } from './security';

/** A role folder: every account has (at most) one of each; the UI shows them unified. */
export type FolderId = 'inbox' | 'sent' | 'drafts' | 'archive' | 'spam' | 'trash';

/**
 * How messages and the UI name a folder: the role (`'inbox'`, …) for role folders, `f<id>` for
 * any other folder (one account's folder, from the engine's local store).
 */
export type FolderKey = FolderId | `f${number}`;

/** A folder of one account (see "Mail engine" in docs/ARCHITECTURE.md). */
export interface Folder {
  readonly key: FolderKey;
  readonly accountId: string;
  readonly role: FolderId | null;
  /** Display name as the server has it (role folders show their translated name instead). */
  readonly name: string;
  /** Parent folder of the same account (role keys are resolved within the account). */
  readonly parentKey: FolderKey | null;
  /** False for a node that only groups other folders (IMAP `\Noselect`). */
  readonly selectable: boolean;
  /** Unsubscribed folders are shown dimmed. */
  readonly subscribed: boolean;
  /** Counts the server reported (`null` until known). */
  readonly unread: number | null;
  readonly total: number | null;
  /** Its messages were synced at least once (custom folders sync when opened). */
  readonly synced: boolean;
}

export function isRoleFolder(key: FolderKey): key is FolderId {
  return FOLDERS.some((f) => f.id === key);
}

export const FOLDERS: readonly { readonly id: FolderId; readonly label: string }[] = [
  { id: 'inbox', label: 'Inbox' },
  { id: 'sent', label: 'Sent' },
  { id: 'drafts', label: 'Drafts' },
  { id: 'archive', label: 'Archive' },
  { id: 'spam', label: 'Spam' },
  { id: 'trash', label: 'Trash' },
];

/** English folder name (fallback for code without `I18n`); the UI uses `FOLDER_KEYS`. */
export function folderLabel(id: FolderId): string {
  return FOLDERS.find((f) => f.id === id)?.label ?? id;
}

/** Catalog key of each folder's name. */
export const FOLDER_KEYS: Readonly<Record<FolderId, MessageKey>> = {
  inbox: 'mail.folder.inbox',
  sent: 'mail.folder.sent',
  drafts: 'mail.folder.drafts',
  archive: 'mail.folder.archive',
  spam: 'mail.folder.spam',
  trash: 'mail.folder.trash',
};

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
  readonly provider?: 'imap' | 'microsoft';
  /** False when the account is connected read-only: no read/flag/move/delete. Default true. */
  readonly canModify?: boolean;
  /** False when the account has no way to send (for example no SMTP server). Default true. */
  readonly canSend?: boolean;
  /** Default 'connected'. */
  readonly status?: AccountStatus;
  readonly statusMessage?: string | null;
}

export type AccountStatus = 'connected' | 'error' | 'signInRequired';

/** Why the account's messages can't be changed (English), or `null` when they can. See `mail.toast.readOnly`. */
export function readOnlyReason(account: Account | undefined): string | null {
  return account && account.canModify === false
    ? `${account.email} is connected read-only: messages can’t be changed from Tabellarius`
    : null;
}

/** Why the account can't send (English), or `null` when it can. See `mail.compose.cannotSend`. */
export function cannotSendReason(account: Account | undefined): string | null {
  return account && account.canSend === false ? 'This account can’t send (no outgoing server).' : null;
}

export interface Address {
  readonly name: string;
  readonly email: string;
}

export interface Attachment {
  /** Position in the message, used to save it. */
  readonly index?: number;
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
  readonly folder: FolderKey;
  readonly date: Date;
  readonly from: Address;
  readonly to: string;
  readonly cc: string;
  readonly subject: string;
  readonly body: MessageBody;
  /**
   * False while only the preview is known (the body shows the preview until the full body is
   * fetched). Absent means loaded.
   */
  readonly bodyLoaded?: boolean;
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
  /**
   * The From address is on the account's trusted-senders list. `security` already reflects it
   * (computed by the engine): informational findings, unless authentication failed or an
   * attachment is risky.
   */
  readonly trustedSender: boolean;
}

/** A From address the user trusts for one account (exact, normalized address). */
export interface TrustedSender {
  readonly accountId: string;
  /** Lower-case ASCII, punycode domain. */
  readonly address: string;
  readonly addedAt: Date;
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

/** A banner and badge are due: findings that drive a verdict (not only informational ones). */
export function isFlaggedBySecurity(message: Message): boolean {
  return !!message.security && message.security.verdict !== 'informational';
}

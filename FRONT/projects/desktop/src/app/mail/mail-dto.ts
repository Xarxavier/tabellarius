// Shapes exchanged with the Rust side (Tauri mail commands) and their mapping to the UI model.

import {
  Account,
  AccountStatus,
  Address,
  Attachment,
  bodyFromText,
  ExternalImage,
  Folder,
  FolderId,
  FolderKey,
  Message,
  MessageBody,
  TrustedSender,
} from './models';
import type { SecurityAssessment } from './security';

export type ServerSecurity = 'tls' | 'starttls' | 'none';

export interface ServerDto {
  readonly host: string;
  readonly port: number;
  readonly security: ServerSecurity;
}

export interface PresetDto {
  readonly id: string;
  readonly label: string;
  readonly domains: readonly string[];
  readonly imap: ServerDto;
  readonly smtp: ServerDto;
  readonly note: string | null;
}

export interface MailCapabilities {
  readonly microsoftAvailable: boolean;
  /** Microsoft accounts connected to Windows can be used (Web Account Manager). */
  readonly windowsAccountsAvailable: boolean;
  readonly presets: readonly PresetDto[];
}

/** A Microsoft account connected to Windows (`mail_windows_accounts`). `id` is opaque. */
export interface WindowsAccountDto {
  readonly id: string;
  readonly email: string;
  readonly displayName: string;
  readonly kind: 'personal' | 'workOrSchool';
}

/**
 * How to sign in to Microsoft: the browser (default), an account connected to Windows, or the
 * Windows dialog for a personal account.
 */
export type MicrosoftSignIn =
  | { readonly kind: 'browser' }
  | { readonly kind: 'windows'; readonly accountId: string }
  | { readonly kind: 'windowsPicker' };

export interface AccountDto {
  readonly id: string;
  readonly label: string;
  readonly email: string;
  readonly kind: string;
  readonly color: string;
  readonly provider: 'imap' | 'microsoft';
  readonly canModify: boolean;
  readonly canSend: boolean;
  readonly status: AccountStatus;
  readonly statusMessage: string | null;
}

export interface ImapAccountInput {
  readonly email: string;
  readonly displayName: string;
  readonly label: string;
  readonly username: string;
  readonly password: string;
  readonly imap: ServerDto;
  readonly smtp: ServerDto | null;
  readonly presetId: string | null;
}

export interface AttachmentDto {
  readonly index: number;
  readonly name: string;
  /** Bytes. */
  readonly size: number;
  readonly contentType: string;
  readonly blockedReason: string | null;
}

export interface MessageDto {
  readonly id: string;
  readonly accountId: string;
  readonly folder: FolderKey;
  /** ISO 8601. */
  readonly date: string;
  readonly from: Address;
  readonly to: string;
  readonly cc: string;
  readonly subject: string;
  readonly preview: string;
  readonly bodyLoaded: boolean;
  /**
   * A stored inspection backs `security`, `attachments` and `images`. False for a local message
   * never inspected (its `bodyLoaded` is true: its own text). Older desktop builds omit it.
   */
  readonly inspected?: boolean;
  readonly unread: boolean;
  readonly flagged: boolean;
  readonly verified: boolean;
  readonly attachments: readonly AttachmentDto[];
  readonly images: readonly ExternalImage[];
  readonly security: SecurityAssessment | null;
  readonly invite: string | null;
  readonly trustedSender: boolean;
  readonly draftText: string | null;
}

export interface MessageBodyDto {
  readonly body: MessageBody;
  readonly security: SecurityAssessment | null;
  readonly attachments: readonly AttachmentDto[];
  readonly images: readonly ExternalImage[];
  readonly invite: string | null;
  readonly verified: boolean;
  readonly trustedSender: boolean;
}

/** `mail_folders` item (camelCase JSON of the engine's `FolderDto`). */
export interface FolderDto {
  readonly key: FolderKey;
  readonly accountId: string;
  readonly role: FolderId | null;
  readonly name: string;
  readonly parentKey: FolderKey | null;
  readonly selectable: boolean;
  readonly subscribed: boolean;
  readonly unread: number | null;
  readonly total: number | null;
  readonly synced: boolean;
}

export function folderFromDto(dto: FolderDto): Folder {
  return { ...dto };
}

export interface TrustedSenderDto {
  readonly accountId: string;
  readonly address: string;
  /** ISO 8601. */
  readonly addedAt: string;
}

export function trustedSenderFromDto(dto: TrustedSenderDto): TrustedSender {
  return { accountId: dto.accountId, address: dto.address, addedAt: new Date(dto.addedAt) };
}

/** "412 KB", "1.2 MB". */
export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${Math.max(0, Math.round(bytes))} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${Math.round(kb)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb < 10 ? mb.toFixed(1) : Math.round(mb)} MB`;
  return `${(mb / 1024).toFixed(1)} GB`;
}

export function attachmentFromDto(dto: AttachmentDto): Attachment {
  return {
    index: dto.index,
    name: dto.name,
    size: formatSize(dto.size),
    ...(dto.blockedReason ? { blockedReason: dto.blockedReason } : {}),
  };
}

export function accountFromDto(dto: AccountDto): Account {
  return { ...dto };
}

/**
 * A message as listed. Its body is the preview until the full body is fetched; a draft's body
 * is its own text, so it counts as loaded.
 */
export function messageFromDto(dto: MessageDto): Message {
  const draftText = dto.draftText ?? undefined;
  const isDraft = draftText !== undefined;
  return {
    id: dto.id,
    accountId: dto.accountId,
    folder: dto.folder,
    date: new Date(dto.date),
    from: dto.from,
    to: dto.to,
    cc: dto.cc,
    subject: dto.subject,
    body: bodyFromText(isDraft ? draftText : dto.preview),
    bodyLoaded: isDraft,
    ...(isDraft ? { draftText } : {}),
    unread: dto.unread,
    flagged: dto.flagged,
    verified: dto.verified,
    needsReply: false,
    attachments: dto.attachments.map(attachmentFromDto),
    images: dto.images,
    security: dto.security,
    ...(dto.invite ? { invite: dto.invite } : {}),
    trustedSender: dto.trustedSender,
  };
}

/** The message with its full body and the parts only known once the body is parsed. */
export function withBody(message: Message, dto: MessageBodyDto): Message {
  const { invite: _invite, ...rest } = message;
  return {
    ...rest,
    body: dto.body,
    bodyLoaded: true,
    security: dto.security,
    attachments: dto.attachments.map(attachmentFromDto),
    images: dto.images,
    verified: dto.verified,
    trustedSender: dto.trustedSender,
    ...(dto.invite ? { invite: dto.invite } : {}),
  };
}

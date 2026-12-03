// Pure queries over messages: filtering, counts, grouping and display helpers.

import type { MessageKey } from '../i18n';
import { Folder, FOLDER_KEYS, FolderKey, isRoleFolder, Message, previewText, Scope } from './models';

export type DateGroup = 'Today' | 'Yesterday' | 'Earlier';

function startOfDay(now: Date): Date {
  const d = new Date(now);
  d.setHours(0, 0, 0, 0);
  return d;
}

export function dateGroup(date: Date, now: Date): DateGroup {
  const today = startOfDay(now);
  if (date >= today) return 'Today';
  const yesterday = new Date(today);
  yesterday.setDate(yesterday.getDate() - 1);
  return date >= yesterday ? 'Yesterday' : 'Earlier';
}

/** Catalog key of each date group's header. */
export const DATE_GROUP_KEYS: Readonly<Record<DateGroup, MessageKey>> = {
  Today: 'mail.group.today',
  Yesterday: 'mail.group.yesterday',
  Earlier: 'mail.group.earlier',
};

const CLOCK_FORMAT: Intl.DateTimeFormatOptions = { hour: '2-digit', minute: '2-digit' };
const SHORT_DATE_FORMAT: Intl.DateTimeFormatOptions = { weekday: 'short', day: 'numeric', month: 'short' };
const formats = new Map<string, Intl.DateTimeFormat>();

function format(locale: string | undefined, options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const id = `${locale ?? ''}${JSON.stringify(options)}`;
  let f = formats.get(id);
  if (!f) {
    f = new Intl.DateTimeFormat(locale, options);
    formats.set(id, f);
  }
  return f;
}

/**
 * "15:04". Pass the UI locale (`I18n.locale()`, read inside a `computed` or template so a
 * language switch re-renders); without it, the runtime's default locale.
 */
export function formatClock(date: Date, locale?: string): string {
  return format(locale, CLOCK_FORMAT).format(date);
}

/** Time for today/yesterday, short date for anything older (locale as in `formatClock`). */
export function formatListTime(date: Date, now: Date, locale?: string): string {
  return dateGroup(date, now) === 'Earlier' ? format(locale, SHORT_DATE_FORMAT).format(date) : formatClock(date, locale);
}

export function inScope(message: Message, scope: Scope): boolean {
  return scope === 'all' || message.accountId === scope;
}

/** Counted in folder badges: unread messages, or every draft in Drafts. */
export function countsTowardBadge(message: Message): boolean {
  return message.folder === 'drafts' || message.unread;
}

export function badgeCount(messages: readonly Message[], scope: Scope, folder: FolderKey): number {
  let n = 0;
  for (const m of messages) {
    if (m.folder === folder && inScope(m, scope) && countsTowardBadge(m)) n++;
  }
  return n;
}

export function matchesFilter(message: Message, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  const haystack = [
    message.subject,
    message.from.name,
    message.from.email,
    message.to,
    previewText(message.body),
  ]
    .join(' ')
    .toLowerCase();
  return haystack.includes(q);
}

/** Messages shown in the list: scope + folder + filter, newest first. */
export function visibleMessages(
  messages: readonly Message[],
  scope: Scope,
  folder: FolderKey,
  query: string,
): Message[] {
  return messages
    .filter((m) => m.folder === folder && inScope(m, scope) && matchesFilter(m, query))
    .sort((a, b) => b.date.getTime() - a.date.getTime());
}

/** Display name of a folder: the translated role name, else the name the server gave it. */
export function folderName(key: FolderKey, folders: readonly Folder[], t: (key: MessageKey) => string): string {
  if (isRoleFolder(key)) return t(FOLDER_KEYS[key]);
  return folders.find((f) => f.key === key)?.name || key;
}

export type ListRow =
  | { readonly kind: 'group'; readonly key: string; readonly label: DateGroup }
  | { readonly kind: 'message'; readonly key: string; readonly message: Message };

/** Interleaves date-group headers with messages (input must be sorted newest first). */
export function listRows(messages: readonly Message[], now: Date): ListRow[] {
  const rows: ListRow[] = [];
  let last: DateGroup | null = null;
  for (const message of messages) {
    const group = dateGroup(message.date, now);
    if (group !== last) {
      rows.push({ kind: 'group', key: `group:${group}`, label: group });
      last = group;
    }
    rows.push({ kind: 'message', key: message.id, message });
  }
  return rows;
}

export function initials(name: string): string {
  const words = name
    .replace(/[^A-Za-z0-9@. ]/g, '')
    .split(/[\s@.]+/)
    .filter(Boolean);
  return ((words[0] ?? '?').charAt(0) + (words[1]?.charAt(0) ?? '')).toUpperCase();
}

/** Stable avatar hue for a name. */
export function hue(name: string): number {
  let h = 0;
  for (let i = 0; i < name.length; i++) h = (h * 31 + name.charCodeAt(i)) % 360;
  return h;
}

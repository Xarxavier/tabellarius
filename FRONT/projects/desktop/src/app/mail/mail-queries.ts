// Pure queries over messages: filtering, counts, grouping and display helpers.

import type { MessageKey } from '../i18n';
import { Account, Folder, FOLDER_KEYS, FolderKey, FOLDERS, isRoleFolder, Message, previewText, Scope } from './models';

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

/**
 * The lowercased text a filter searches, per message object (messages are immutable: a change
 * is a new object), so typing in the filter does not rebuild it for the whole mailbox.
 */
const haystacks = new WeakMap<Message, string>();

function haystackOf(message: Message): string {
  let haystack = haystacks.get(message);
  if (haystack === undefined) {
    haystack = [message.subject, message.from.name, message.from.email, message.to, previewText(message.body)]
      .join(' ')
      .toLowerCase();
    haystacks.set(message, haystack);
  }
  return haystack;
}

export function matchesFilter(message: Message, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  return haystackOf(message).includes(q);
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

/** A node of the folder pane: the Favorites group, an account, or a folder. */
export interface FolderNode {
  /** Unique in the tree: `favorites`, `fav:<role>`, `acc:<account>`, `<account>:<key>`. */
  readonly id: string;
  readonly kind: 'group' | 'favorite' | 'account' | 'folder';
  readonly label: string;
  /** Where activating it goes: unified (`all`) for favorites, else the account. */
  readonly scope: Scope;
  /** The folder it opens; `null` for the group and account headers. */
  readonly folder: FolderKey | null;
  /** False for headers and for folders that only group others (nothing to open). */
  readonly selectable: boolean;
  readonly subscribed: boolean;
  /** Server-reported unread count of a custom folder (`null`: unknown or a role folder). */
  readonly unread: number | null;
  readonly children: readonly FolderNode[];
}

const ROLE_ORDER = new Map(FOLDERS.map((f, i) => [f.id as FolderKey, i]));

/**
 * The folder pane's tree: Favorites (the role folders, unified across accounts) on top, then
 * each account with its own folders as the server nests them (role folders first, in the usual
 * order, then the others by name). Without any folder known yet, Favorites lists every role.
 */
export function folderTree(
  folders: readonly Folder[],
  accounts: readonly Account[],
  t: (key: MessageKey) => string,
): FolderNode[] {
  const roles = FOLDERS.filter((f) => !folders.length || folders.some((x) => x.role === f.id));
  const favorites: FolderNode = {
    id: 'favorites',
    kind: 'group',
    label: t('mail.tree.favorites'),
    scope: 'all',
    folder: null,
    selectable: false,
    subscribed: true,
    unread: null,
    children: roles.map((f) => ({
      id: `fav:${f.id}`,
      kind: 'favorite',
      label: t(FOLDER_KEYS[f.id]),
      scope: 'all',
      folder: f.id,
      selectable: true,
      subscribed: true,
      unread: null,
      children: [],
    })),
  };
  const rank = (n: FolderNode) => (n.folder && isRoleFolder(n.folder) ? ROLE_ORDER.get(n.folder)! : FOLDERS.length);
  const byName = (a: FolderNode, b: FolderNode) => rank(a) - rank(b) || a.label.localeCompare(b.label);
  const accountNodes = accounts.map((account): FolderNode => {
    const own = folders.filter((f) => f.accountId === account.id);
    const keys = new Set(own.map((f) => f.key));
    const placed = new Set<FolderKey>();
    const build = (folder: Folder): FolderNode => {
      placed.add(folder.key);
      const children = own
        .filter((f) => f.parentKey === folder.key && !placed.has(f.key))
        .map(build)
        .sort(byName);
      return {
        id: `${account.id}:${folder.key}`,
        kind: 'folder',
        label: folder.role ? t(FOLDER_KEYS[folder.role]) : folder.name || folder.key,
        scope: account.id,
        folder: folder.key,
        selectable: folder.selectable,
        subscribed: folder.subscribed,
        unread: folder.role ? null : folder.unread,
        children,
      };
    };
    const roots = own.filter((f) => !f.parentKey || !keys.has(f.parentKey) || f.parentKey === f.key);
    return {
      id: `acc:${account.id}`,
      kind: 'account',
      label: account.label,
      scope: account.id,
      folder: null,
      selectable: false,
      subscribed: true,
      unread: null,
      children: roots.map(build).sort(byName),
    };
  });
  return [favorites, ...accountNodes];
}

/** A tree node as rendered (flat, WAI-ARIA tree attributes). */
export interface TreeRow {
  readonly node: FolderNode;
  /** 1-based. */
  readonly level: number;
  readonly parentId: string | null;
  readonly posInSet: number;
  readonly setSize: number;
}

/** Headers start open, folders closed; `toggled` holds the ids the user flipped. */
export function isExpanded(node: FolderNode, toggled: ReadonlySet<string>): boolean {
  const byDefault = node.kind === 'group' || node.kind === 'account';
  return byDefault !== toggled.has(node.id);
}

/** The rows shown: every node whose ancestors are all expanded, depth first. */
export function treeRows(nodes: readonly FolderNode[], toggled: ReadonlySet<string>): TreeRow[] {
  const rows: TreeRow[] = [];
  const walk = (list: readonly FolderNode[], level: number, parentId: string | null) => {
    list.forEach((node, i) => {
      rows.push({ node, level, parentId, posInSet: i + 1, setSize: list.length });
      if (node.children.length && isExpanded(node, toggled)) walk(node.children, level + 1, node.id);
    });
  };
  walk(nodes, 1, null);
  return rows;
}

/** A folder messages can be moved to, as the "Move to…" picker and the palette offer it. */
export interface MoveTarget {
  readonly key: FolderKey;
  /** Folder name; a nested folder shows its path ("Projects › Alpha"). */
  readonly label: string;
}

/**
 * Where these messages can go: every openable folder of their account when they all belong to
 * one, else the role folders (each message goes to its own account's). `mixed` says the
 * selection spans accounts. The folder they are all in already is left out.
 */
export function moveTargets(
  ids: readonly string[],
  messages: readonly Message[],
  folders: readonly Folder[],
  t: (key: MessageKey) => string,
): { readonly targets: MoveTarget[]; readonly mixed: boolean } {
  const set = new Set(ids);
  const selected = messages.filter((m) => set.has(m.id));
  const accounts = new Set(selected.map((m) => m.accountId));
  const current = new Set(selected.map((m) => m.folder));
  const here = current.size === 1 ? [...current][0] : null;
  const roles: MoveTarget[] = FOLDERS.map((f) => ({ key: f.id, label: t(FOLDER_KEYS[f.id]) }));
  if (accounts.size !== 1) {
    return { targets: roles.filter((r) => r.key !== here), mixed: accounts.size > 1 };
  }
  const account = [...accounts][0]!;
  const own = folders.filter((f) => f.accountId === account);
  const path = (folder: Folder): string => {
    const names: string[] = [];
    let at: Folder | undefined = folder;
    for (let depth = 0; at && depth < 16; depth++) {
      names.unshift(at.role ? t(FOLDER_KEYS[at.role]) : at.name || at.key);
      const parent: FolderKey | null = at.parentKey;
      at = parent ? own.find((f) => f.key === parent) : undefined;
    }
    return names.join(' › ');
  };
  const custom = own
    .filter((f) => !f.role && f.selectable)
    .map((f) => ({ key: f.key, label: path(f) }))
    .sort((a, b) => a.label.localeCompare(b.label));
  const ownRoles = own.length ? roles.filter((r) => own.some((f) => f.role === r.key)) : roles;
  return { targets: [...ownRoles, ...custom].filter((x) => x.key !== here), mixed: false };
}

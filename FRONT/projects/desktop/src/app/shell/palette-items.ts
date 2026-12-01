import { matchesQuery, PaletteItem } from '@tab/ui';

import { CalendarViewKind, VIEW_LABELS } from '../calendar/calendar-view';
import { formatRange } from '../calendar/format';
import { Occurrence } from '../calendar/models';
import { badgeCount, formatListTime } from '../mail/mail-queries';
import { markConfusables } from '../mail/security';
import { Account, FOLDERS, folderLabel, FolderId, isFlaggedBySecurity, Message, Scope } from '../mail/models';
import { AppModule } from './shell-state';

export type PaletteCommand =
  | { readonly type: 'compose' }
  | { readonly type: 'sync' }
  | { readonly type: 'assistant' }
  | { readonly type: 'settings' }
  | { readonly type: 'density' }
  | { readonly type: 'lock' }
  | { readonly type: 'folder'; readonly scope: Scope; readonly folder: FolderId }
  | { readonly type: 'message'; readonly id: string }
  | { readonly type: 'module'; readonly module: AppModule }
  | { readonly type: 'newEvent' }
  | { readonly type: 'today' }
  | { readonly type: 'calendarView'; readonly view: CalendarViewKind }
  | { readonly type: 'event'; readonly key: string };

export interface PaletteContext {
  readonly accounts: readonly Account[];
  readonly messages: readonly Message[];
  readonly now: Date;
  readonly assistantOpen: boolean;
  readonly settingsOpen: boolean;
  readonly density: string;
  readonly module: AppModule;
  /** Upcoming occurrences (display zone), searched by title. */
  readonly upcoming: readonly Occurrence[];
  readonly displayTz: string;
}

export interface PaletteEntry {
  readonly item: PaletteItem;
  readonly command: PaletteCommand;
}

/**
 * Palette results for a query: actions, then folders (every account when searching, the
 * unified scope otherwise), then messages (recent ones when the query is empty).
 */
export function buildPaletteEntries(query: string, ctx: PaletteContext): PaletteEntry[] {
  const q = query.trim();
  const entries: PaletteEntry[] = [];

  const actions: { label: string; sub?: string; icon: PaletteItem['icon']; hint?: string; command: PaletteCommand }[] = [
    { label: 'New message', icon: 'pen', hint: 'Compose', command: { type: 'compose' } },
    { label: 'Sync all accounts', icon: 'sync', command: { type: 'sync' } },
    {
      label: ctx.assistantOpen ? 'Collapse the assistant' : 'Ask the assistant',
      icon: 'spark',
      command: { type: 'assistant' },
    },
    { label: ctx.settingsOpen ? 'Close settings' : 'Open settings', icon: 'gear', command: { type: 'settings' } },
    { label: 'Switch list density', sub: `Now ${ctx.density}`, icon: 'rows', command: { type: 'density' } },
    { label: 'Lock the vault', icon: 'lock', command: { type: 'lock' } },
    ctx.module === 'mail'
      ? { label: 'Open calendar', icon: 'calendar', command: { type: 'module', module: 'calendar' } }
      : { label: 'Open mail', icon: 'mail', command: { type: 'module', module: 'mail' } },
    { label: 'New event', icon: 'calendar', hint: 'Calendar', command: { type: 'newEvent' } },
    { label: 'Calendar: go to today', icon: 'clock', command: { type: 'today' } },
    ...(Object.keys(VIEW_LABELS) as CalendarViewKind[]).map((view) => ({
      label: `Calendar: ${VIEW_LABELS[view].toLowerCase()} view`,
      icon: 'calendar' as const,
      command: { type: 'calendarView', view } as PaletteCommand,
    })),
  ];
  // Without a query, calendar views stay out of the way.
  for (const a of actions) {
    if (!q && a.command.type === 'calendarView') continue;
    if (matchesQuery(q, a.label, a.sub)) {
      entries.push({
        item: { id: `action:${a.command.type}`, group: 'Actions', label: a.label, sub: a.sub, icon: a.icon, hint: a.hint },
        command: a.command,
      });
    }
  }

  const scopes: { id: Scope; label: string }[] = [{ id: 'all', label: 'All accounts' }, ...ctx.accounts];
  const folders: PaletteEntry[] = [];
  for (const scope of scopes) {
    if (!q && scope.id !== 'all') continue;
    for (const folder of FOLDERS) {
      const label = `Go to ${folder.label}`;
      if (!matchesQuery(q, label, folder.label, scope.label)) continue;
      const n = badgeCount(ctx.messages, scope.id, folder.id);
      folders.push({
        item: {
          id: `folder:${scope.id}:${folder.id}`,
          group: 'Folders',
          label,
          sub: scope.label,
          icon: folder.id,
          hint: n ? `${n} ${folder.id === 'drafts' ? 'drafts' : 'unread'}` : '',
        },
        command: { type: 'folder', scope: scope.id, folder: folder.id },
      });
    }
  }
  entries.push(...folders.slice(0, q ? 8 : 6));

  const messages = ctx.messages
    .filter((m) => matchesQuery(q, m.subject, m.from.name, m.from.email))
    .sort((a, b) => b.date.getTime() - a.date.getTime())
    .slice(0, q ? 8 : 4);
  for (const m of messages) {
    const account = ctx.accounts.find((a) => a.id === m.accountId);
    entries.push({
      item: {
        id: `message:${m.id}`,
        group: q ? 'Messages' : 'Recent messages',
        label: m.subject,
        segments: markConfusables(m.subject),
        sub: `${m.from.name} · ${account?.label ?? ''} › ${folderLabel(m.folder)}`,
        icon: isFlaggedBySecurity(m) ? 'spam' : 'mail',
        hint: formatListTime(m.date, ctx.now),
      },
      command: { type: 'message', id: m.id },
    });
  }
  const events = ctx.upcoming
    .filter((o) => (q ? matchesQuery(q, o.event.title, o.event.location) : false))
    .slice(0, 6);
  for (const o of events) {
    entries.push({
      item: {
        id: `event:${o.key}`,
        group: 'Events',
        label: o.event.title,
        sub: [formatRange(o, ctx.displayTz), o.event.location].filter(Boolean).join(' · '),
        icon: 'calendar',
      },
      command: { type: 'event', key: o.key },
    });
  }
  return entries;
}

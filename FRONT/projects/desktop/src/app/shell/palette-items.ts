import { matchesQuery, PaletteItem } from '@tab/ui';

import { CALENDAR_VIEW_LABELS, CALENDAR_VIEWS, CalendarViewKind } from '../calendar/calendar-view';
import { formatRange } from '../calendar/format';
import { Occurrence } from '../calendar/models';
import { I18n, Language, LANGUAGE_NAMES, MessageKey } from '../i18n';
import { badgeCount, folderName, formatListTime, moveTargets } from '../mail/mail-queries';
import { confusableLabel, markConfusables } from '../mail/security';
import { Account, Folder, FOLDERS, FolderKey, isFlaggedBySecurity, isRoleFolder, Message, Scope } from '../mail/models';
import { AppModule } from './shell-state';

export type PaletteCommand =
  | { readonly type: 'compose' }
  | { readonly type: 'sync' }
  | { readonly type: 'assistant' }
  | { readonly type: 'settings' }
  | { readonly type: 'density' }
  | { readonly type: 'language'; readonly language: Language }
  | { readonly type: 'lock' }
  | { readonly type: 'folder'; readonly scope: Scope; readonly folder: FolderKey }
  | { readonly type: 'message'; readonly id: string }
  | { readonly type: 'moveTo'; readonly ids: readonly string[]; readonly folder: FolderKey }
  | { readonly type: 'module'; readonly module: AppModule }
  | { readonly type: 'newEvent' }
  | { readonly type: 'today' }
  | { readonly type: 'calendarView'; readonly view: CalendarViewKind }
  | { readonly type: 'event'; readonly key: string };

export interface PaletteContext {
  readonly accounts: readonly Account[];
  readonly messages: readonly Message[];
  /** Every account's folders (custom folders are offered by name). Empty when unknown. */
  readonly folders?: readonly Folder[];
  /** The checked (or else the open) messages: "Move to …" entries act on them. */
  readonly moveIds?: readonly string[];
  readonly now: Date;
  readonly assistantOpen: boolean;
  readonly settingsOpen: boolean;
  readonly density: 'comfortable' | 'compact';
  readonly module: AppModule;
  /** Upcoming occurrences (display zone), searched by title. */
  readonly upcoming: readonly Occurrence[];
  readonly displayTz: string;
  /** Labels, dates and the language command follow the UI language. */
  readonly i18n: I18n;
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
  const { i18n } = ctx;
  const t = (key: MessageKey, params?: Record<string, string | number>) => i18n.t(key, params);
  const entries: PaletteEntry[] = [];
  const language = i18n.language();
  const other: Language = language === 'es' ? 'en' : 'es';

  const actions: { label: string; sub?: string; icon: PaletteItem['icon']; hint?: string; command: PaletteCommand }[] = [
    { label: t('palette.newMessage'), icon: 'pen', hint: t('palette.compose'), command: { type: 'compose' } },
    { label: t('palette.syncAll'), icon: 'sync', command: { type: 'sync' } },
    {
      label: t(ctx.assistantOpen ? 'palette.collapseAssistant' : 'palette.askAssistant'),
      icon: 'spark',
      command: { type: 'assistant' },
    },
    { label: t(ctx.settingsOpen ? 'palette.closeSettings' : 'palette.openSettings'), icon: 'gear', command: { type: 'settings' } },
    {
      label: t('palette.density'),
      sub: t('palette.now', { x: t(`settings.density.${ctx.density}`) }),
      icon: 'rows',
      command: { type: 'density' },
    },
    {
      // Named in the target language, so it can be found in either ("Language: Español").
      label: t('palette.language', { l: LANGUAGE_NAMES[other] }),
      sub: t('palette.now', { x: LANGUAGE_NAMES[language] }),
      icon: 'globe',
      command: { type: 'language', language: other },
    },
    { label: t('palette.lockVault'), icon: 'lock', command: { type: 'lock' } },
    ctx.module === 'mail'
      ? { label: t('palette.openCalendar'), icon: 'calendar', command: { type: 'module', module: 'calendar' } }
      : { label: t('palette.openMail'), icon: 'mail', command: { type: 'module', module: 'mail' } },
    { label: t('palette.newEvent'), icon: 'calendar', hint: t('palette.calendar'), command: { type: 'newEvent' } },
    { label: t('palette.today'), icon: 'clock', command: { type: 'today' } },
    ...CALENDAR_VIEWS.map((view: CalendarViewKind) => ({
      label: t('palette.calendarView', { v: t(CALENDAR_VIEW_LABELS[view]).toLocaleLowerCase(i18n.locale()) }),
      icon: 'calendar' as const,
      command: { type: 'calendarView', view } as PaletteCommand,
    })),
  ];
  // Without a query, calendar views stay out of the way.
  for (const a of actions) {
    if (!q && a.command.type === 'calendarView') continue;
    if (matchesQuery(q, a.label, a.sub)) {
      entries.push({
        item: { id: `action:${a.command.type}`, group: t('palette.actions'), label: a.label, sub: a.sub, icon: a.icon, hint: a.hint },
        command: a.command,
      });
    }
  }

  const scopes: { id: Scope; label: string }[] = [{ id: 'all', label: t('palette.allAccounts') }, ...ctx.accounts];
  const folders: PaletteEntry[] = [];
  for (const scope of scopes) {
    if (!q && scope.id !== 'all') continue;
    for (const folder of FOLDERS) {
      const folderName = t(`mail.folder.${folder.id}`);
      const label = t('palette.goTo', { f: folderName });
      if (!matchesQuery(q, label, folderName, scope.label)) continue;
      const n = badgeCount(ctx.messages, scope.id, folder.id);
      folders.push({
        item: {
          id: `folder:${scope.id}:${folder.id}`,
          group: t('palette.folders'),
          label,
          sub: scope.label,
          icon: folder.id,
          hint: n ? t(folder.id === 'drafts' ? 'palette.draftsHint' : 'palette.unreadHint', { n }) : '',
        },
        command: { type: 'folder', scope: scope.id, folder: folder.id },
      });
    }
  }
  // Custom folders are found by name (they belong to one account).
  if (q) {
    for (const folder of ctx.folders ?? []) {
      if (folder.role || !folder.selectable) continue;
      const account = ctx.accounts.find((a) => a.id === folder.accountId);
      const label = t('palette.goTo', { f: folder.name });
      if (!matchesQuery(q, label, folder.name, account?.label)) continue;
      folders.push({
        item: {
          id: `folder:${folder.accountId}:${folder.key}`,
          group: t('palette.folders'),
          label,
          sub: account?.label ?? '',
          icon: 'folder',
          hint: folder.unread ? t('palette.unreadHint', { n: folder.unread }) : '',
        },
        command: { type: 'folder', scope: folder.accountId, folder: folder.key },
      });
    }
  }
  entries.push(...folders.slice(0, q ? 8 : 6));

  // "Move to …" for the checked or open messages, once the user types.
  const moveIds = ctx.moveIds ?? [];
  if (q && moveIds.length) {
    const { targets } = moveTargets(moveIds, ctx.messages, ctx.folders ?? [], t);
    const moves: PaletteEntry[] = [];
    for (const target of targets) {
      const label = t('palette.moveTo', { f: target.label });
      if (!matchesQuery(q, label, target.label)) continue;
      moves.push({
        item: {
          id: `move:${target.key}`,
          group: t('palette.actions'),
          label,
          icon: isRoleFolder(target.key) ? target.key : 'folder',
        },
        command: { type: 'moveTo', ids: moveIds, folder: target.key },
      });
    }
    entries.push(...moves.slice(0, 6));
  }

  const messages = ctx.messages
    .filter((m) => matchesQuery(q, m.subject, m.from.name, m.from.email))
    .sort((a, b) => b.date.getTime() - a.date.getTime())
    .slice(0, q ? 8 : 4);
  const mark = confusableLabel(i18n);
  for (const m of messages) {
    const account = ctx.accounts.find((a) => a.id === m.accountId);
    entries.push({
      item: {
        id: `message:${m.id}`,
        group: t(q ? 'palette.messages' : 'palette.recentMessages'),
        label: m.subject,
        segments: markConfusables(m.subject, mark),
        sub: `${m.from.name} · ${account?.label ?? ''} › ${folderName(m.folder, ctx.folders ?? [], t)}`,
        icon: isFlaggedBySecurity(m) ? 'spam' : 'mail',
        hint: formatListTime(m.date, ctx.now, i18n.locale()),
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
        group: t('palette.events'),
        label: o.event.title,
        sub: [formatRange(o, ctx.displayTz, i18n), o.event.location].filter(Boolean).join(' · '),
        icon: 'calendar',
      },
      command: { type: 'event', key: o.key },
    });
  }
  return entries;
}

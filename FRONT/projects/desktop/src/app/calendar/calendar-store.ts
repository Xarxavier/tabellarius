import { Signal } from '@angular/core';

import { Undo } from '../mail/mail-store';
import { Invite } from './ics';
import { Calendar, CalendarEvent, EventDraft, Occurrence, PartStat } from './models';
import { expandAll } from './recurrence';

export type MoveScope = 'occurrence' | 'series';

/**
 * Calendar port, same pattern as MailStore: signals for reading, immediate mutations that return
 * an undo. Adapters later: CalDAV (VEVENT/VTODO over WebDAV) and Microsoft Graph (/events).
 */
export abstract class CalendarStore {
  abstract readonly calendars: Signal<readonly Calendar[]>;
  abstract readonly events: Signal<readonly CalendarEvent[]>;

  abstract setVisible(calendarId: string, visible: boolean): void;
  abstract create(draft: EventDraft): CalendarEvent;
  abstract update(uid: string, draft: EventDraft): Undo;
  /** Deletes the whole event (every occurrence). */
  abstract delete(uid: string): Undo;
  /** Removes one occurrence of a recurring event (EXDATE). */
  abstract deleteOccurrence(uid: string, recurrenceId: string): Undo;
  /**
   * Moves/resizes an occurrence to new wall-clock times in the event's zone. For a recurring
   * event, `occurrence` stores a RECURRENCE-ID override; `series` shifts the whole series.
   */
  abstract move(uid: string, recurrenceId: string, start: string, end: string, scope: MoveScope): Undo;
  /** Replies to an invitation: adds or updates the event in the account's default calendar. */
  abstract respond(invite: Invite, response: Exclude<PartStat, 'NEEDS-ACTION'>, accountId: string): Undo;
}

/** Occurrences to show: visible calendars only, declined invitations hidden. */
export function visibleOccurrences(
  events: readonly CalendarEvent[],
  calendars: readonly Calendar[],
  from: Date,
  to: Date,
  displayTz: string,
): Occurrence[] {
  const visible = new Set(calendars.filter((c) => c.visible).map((c) => c.id));
  return expandAll(
    events.filter((e) => visible.has(e.calendarId) && e.myResponse !== 'DECLINED'),
    from,
    to,
    displayTz,
  );
}

/** Timed occurrences (any calendar) overlapping [start, end), except the given event. */
export function findConflicts(
  events: readonly CalendarEvent[],
  start: Date,
  end: Date,
  displayTz: string,
  excludeUid?: string,
): Occurrence[] {
  if (!(end > start)) return [];
  return expandAll(
    events.filter((e) => e.uid !== excludeUid && !e.allDay && e.myResponse !== 'DECLINED'),
    start,
    end,
    displayTz,
  );
}

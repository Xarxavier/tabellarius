import { inject, Injectable, InjectionToken, signal } from '@angular/core';

import { CLOCK, Undo } from '../mail/mail-store';
import { CalendarStore, MoveScope } from './calendar-store';
import { Invite } from './ics';
import { mockCalendars, mockEvents } from './mock-calendar';
import { Calendar, CalendarEvent, EventDraft, PartStat } from './models';
import { diffMinutesLocal, formatLocal, parseLocal, systemTimeZone, addMinutesLocal } from './tz';

/** The zone the user sees the calendar in. Settings can change it at runtime. */
export const DISPLAY_TIME_ZONE = new InjectionToken<string>('DISPLAY_TIME_ZONE', {
  providedIn: 'root',
  factory: () => systemTimeZone(),
});

let uidSequence = 0;

/** New iCalendar UID (random, globally unique, no host name). */
export function newUid(): string {
  const random =
    typeof crypto !== 'undefined' && 'randomUUID' in crypto ? crypto.randomUUID() : `${Date.now()}-${++uidSequence}`;
  return `${random}@tabellarius`;
}

/** Demo calendars and events. Nothing leaves the process. */
@Injectable()
export class InMemoryCalendarStore extends CalendarStore {
  private readonly now = inject(CLOCK);
  private readonly tz = inject(DISPLAY_TIME_ZONE);
  private readonly cals = signal<readonly Calendar[]>(mockCalendars());
  private readonly all = signal<readonly CalendarEvent[]>(mockEvents(this.now(), this.tz));

  readonly calendars = this.cals.asReadonly();
  readonly events = this.all.asReadonly();

  private find(uid: string): CalendarEvent | undefined {
    return this.all().find((e) => e.uid === uid);
  }

  private replace(uid: string, next: CalendarEvent | null): Undo {
    const before = this.find(uid);
    this.all.update((list) =>
      next ? (before ? list.map((e) => (e.uid === uid ? next : e)) : [...list, next]) : list.filter((e) => e.uid !== uid),
    );
    let done = false;
    return () => {
      if (done) return;
      done = true;
      this.all.update((list) => {
        const without = list.filter((e) => e.uid !== uid);
        return before ? [...without, before] : without;
      });
    };
  }

  setVisible(calendarId: string, visible: boolean): void {
    this.cals.update((list) => list.map((c) => (c.id === calendarId ? { ...c, visible } : c)));
  }

  create(draft: EventDraft): CalendarEvent {
    const event: CalendarEvent = {
      uid: newUid(),
      ...draft,
      exdates: [],
      overrides: {},
      organizer: null,
      sequence: 0,
      myResponse: null,
    };
    this.all.update((list) => [...list, event]);
    return event;
  }

  update(uid: string, draft: EventDraft): Undo {
    const existing = this.find(uid);
    if (!existing) return () => undefined;
    const timesChanged =
      existing.start !== draft.start || existing.end !== draft.end || existing.tzid !== draft.tzid;
    return this.replace(uid, {
      ...existing,
      ...draft,
      // Changing the series times invalidates per-occurrence exceptions.
      exdates: timesChanged ? [] : existing.exdates,
      overrides: timesChanged ? {} : existing.overrides,
      sequence: existing.sequence + 1,
    });
  }

  delete(uid: string): Undo {
    return this.replace(uid, null);
  }

  deleteOccurrence(uid: string, recurrenceId: string): Undo {
    const existing = this.find(uid);
    if (!existing) return () => undefined;
    if (!existing.rrule) return this.delete(uid);
    const { [recurrenceId]: _removed, ...overrides } = existing.overrides;
    return this.replace(uid, { ...existing, exdates: [...existing.exdates, recurrenceId], overrides });
  }

  move(uid: string, recurrenceId: string, start: string, end: string, scope: MoveScope): Undo {
    const existing = this.find(uid);
    if (!existing) return () => undefined;
    parseLocal(start);
    parseLocal(end);
    if (end <= start) throw new Error('an event must end after it starts');
    if (!existing.rrule) return this.replace(uid, { ...existing, start, end, sequence: existing.sequence + 1 });
    if (scope === 'occurrence') {
      return this.replace(uid, {
        ...existing,
        overrides: { ...existing.overrides, [recurrenceId]: { start, end } },
        sequence: existing.sequence + 1,
      });
    }
    // Series: shift DTSTART/DTEND by the same wall-clock delta as this occurrence.
    const original = existing.overrides[recurrenceId]?.start ?? recurrenceId;
    const delta = diffMinutesLocal(parseLocal(original), parseLocal(start));
    const length = diffMinutesLocal(parseLocal(start), parseLocal(end));
    const newStart = addMinutesLocal(parseLocal(existing.start), delta);
    return this.replace(uid, {
      ...existing,
      start: formatLocal(newStart),
      end: formatLocal(addMinutesLocal(newStart, length)),
      exdates: [],
      overrides: {},
      sequence: existing.sequence + 1,
    });
  }

  respond(invite: Invite, response: Exclude<PartStat, 'NEEDS-ACTION'>, accountId: string): Undo {
    const calendar =
      this.cals().find((c) => c.accountId === accountId && c.isDefault) ?? this.cals().find((c) => c.accountId === accountId);
    if (!calendar) return () => undefined;
    const existing = this.find(invite.uid);
    // An older copy of the invitation never overwrites a newer one.
    const base = existing && existing.sequence > invite.sequence ? existing : null;
    const event: CalendarEvent = base
      ? { ...base, myResponse: response }
      : {
          uid: invite.uid,
          calendarId: existing?.calendarId ?? calendar.id,
          title: invite.title,
          allDay: invite.allDay,
          start: invite.start,
          end: invite.end,
          tzid: invite.tzid,
          rrule: invite.rrule,
          exdates: [],
          overrides: {},
          location: invite.location,
          organizer: invite.organizer,
          attendees: invite.attendees,
          reminders: [15],
          notes: invite.notes,
          sequence: invite.sequence,
          myResponse: response,
        };
    return this.replace(invite.uid, event);
  }
}

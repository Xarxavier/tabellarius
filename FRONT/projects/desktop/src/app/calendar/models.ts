// Calendar model, after RFC 5545 (iCalendar): UID, DTSTART/DTEND with TZID, RRULE, EXDATE and
// RECURRENCE-ID overrides. Designed to map onto CalDAV (VEVENT) and Microsoft Graph (event,
// patternedRecurrence) adapters.

export type Weekday = 'MO' | 'TU' | 'WE' | 'TH' | 'FR' | 'SA' | 'SU';
export const WEEKDAYS: readonly Weekday[] = ['MO', 'TU', 'WE', 'TH', 'FR', 'SA', 'SU'];

export type Frequency = 'DAILY' | 'WEEKLY' | 'MONTHLY' | 'YEARLY';

/** RRULE subset: FREQ, INTERVAL, BYDAY (weekly), COUNT, UNTIL. */
export interface RecurrenceRule {
  readonly freq: Frequency;
  readonly interval: number;
  /** WEEKLY only; defaults to DTSTART's weekday. */
  readonly byDay?: readonly Weekday[];
  readonly count?: number;
  /** Inclusive end, as an ISO instant (RRULE UNTIL is UTC). */
  readonly until?: string;
}

export type PartStat = 'NEEDS-ACTION' | 'ACCEPTED' | 'TENTATIVE' | 'DECLINED';

export interface Attendee {
  readonly email: string;
  readonly name?: string;
  readonly partstat: PartStat;
}

export interface Calendar {
  readonly id: string;
  readonly accountId: string;
  readonly name: string;
  readonly color: string;
  readonly visible: boolean;
  /** Where new events of the account go. */
  readonly isDefault: boolean;
}

/** A moved occurrence of a recurring event (RECURRENCE-ID override). */
export interface OccurrenceOverride {
  readonly start: string;
  readonly end: string;
}

export interface CalendarEvent {
  /** iCalendar UID: stable across moves, replies and providers. */
  readonly uid: string;
  readonly calendarId: string;
  readonly title: string;
  readonly allDay: boolean;
  /**
   * Wall-clock start and end ("YYYY-MM-DDTHH:mm") in `tzid`. All-day events use midnights with
   * an exclusive end and are floating (shown on the same dates in any zone).
   */
  readonly start: string;
  readonly end: string;
  /** IANA zone (TZID); `null` for floating all-day events. */
  readonly tzid: string | null;
  readonly rrule: RecurrenceRule | null;
  /** EXDATE: occurrence starts (wall clock) removed from the series. */
  readonly exdates: readonly string[];
  /** Keyed by RECURRENCE-ID (the original occurrence start, wall clock). */
  readonly overrides: Readonly<Record<string, OccurrenceOverride>>;
  readonly location: string;
  readonly organizer: Attendee | null;
  readonly attendees: readonly Attendee[];
  /** Minutes before start (VALARM TRIGGER). */
  readonly reminders: readonly number[];
  readonly notes: string;
  /** iCalendar SEQUENCE (bumped by the organizer on changes). */
  readonly sequence: number;
  /** The user's own reply, for events that came as invitations. */
  readonly myResponse: PartStat | null;
}

/** One concrete occurrence in time, produced by expanding an event over a range. */
export interface Occurrence {
  /** `${uid}|${recurrenceId}` */
  readonly key: string;
  readonly uid: string;
  /** Original wall-clock start (RECURRENCE-ID). */
  readonly recurrenceId: string;
  readonly start: Date;
  readonly end: Date;
  readonly allDay: boolean;
  /** For all-day occurrences: first and exclusive last local date. */
  readonly startDate?: string;
  readonly endDate?: string;
  readonly event: CalendarEvent;
}

/** What the editor produces. */
export interface EventDraft {
  readonly calendarId: string;
  readonly title: string;
  readonly allDay: boolean;
  readonly start: string;
  readonly end: string;
  readonly tzid: string | null;
  readonly rrule: RecurrenceRule | null;
  readonly location: string;
  readonly attendees: readonly Attendee[];
  readonly reminders: readonly number[];
  readonly notes: string;
}

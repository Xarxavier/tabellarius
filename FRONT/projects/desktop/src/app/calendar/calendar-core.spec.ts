import { TestBed } from '@angular/core/testing';

import { I18n } from '../i18n';
import { CLOCK } from '../mail/mail-store';
import { DISPLAY_TIME_ZONE, findConflicts, visibleOccurrences } from './calendar-store';
import { ICS_LIMITS, parseInvite } from './ics';
import { InMemoryCalendarStore } from '../testing/in-memory-calendar-store';
import { CalendarEvent } from './models';
import { describeRule, expandEvent, formatRRule, MAX_EXPANSION_STEPS, parseRRule } from './recurrence';
import { instantOf, isValidTimeZone, offsetMinutes, parseLocal, wallTimeOf } from './tz';

const MADRID = 'Europe/Madrid';
const NEW_YORK = 'America/New_York';

function event(partial: Partial<CalendarEvent>): CalendarEvent {
  return {
    uid: 'e1@test',
    calendarId: 'c1',
    title: 'Test',
    allDay: false,
    start: '2026-03-23T09:00',
    end: '2026-03-23T10:00',
    tzid: MADRID,
    rrule: null,
    exdates: [],
    overrides: {},
    location: '',
    organizer: null,
    attendees: [],
    reminders: [],
    notes: '',
    sequence: 0,
    myResponse: null,
    ...partial,
  };
}

const iso = (d: Date) => d.toISOString();

describe('time zones', () => {
  it('converts wall time to instants on both sides of DST', () => {
    expect(iso(instantOf(parseLocal('2026-03-28T09:00'), MADRID))).toBe('2026-03-28T08:00:00.000Z'); // CET +1
    expect(iso(instantOf(parseLocal('2026-03-30T09:00'), MADRID))).toBe('2026-03-30T07:00:00.000Z'); // CEST +2
    expect(offsetMinutes(new Date('2026-07-01T12:00:00Z'), NEW_YORK)).toBe(-240);
    expect(offsetMinutes(new Date('2026-12-01T12:00:00Z'), NEW_YORK)).toBe(-300);
  });

  it('moves a time inside the spring-forward gap after the gap (RFC 5545)', () => {
    // 2026-03-29 02:30 does not exist in Madrid (02:00 → 03:00).
    const t = instantOf(parseLocal('2026-03-29T02:30'), MADRID);
    expect(iso(t)).toBe('2026-03-29T01:30:00.000Z');
    expect(wallTimeOf(t, MADRID)).toMatchObject({ hour: 3, minute: 30 });
  });

  it('takes the first occurrence of an ambiguous fall-back time', () => {
    // 2026-10-25 02:30 happens twice in Madrid (03:00 → 02:00); the first is still CEST.
    expect(iso(instantOf(parseLocal('2026-10-25T02:30'), MADRID))).toBe('2026-10-25T00:30:00.000Z');
  });

  it('rejects invalid zones and dates', () => {
    expect(isValidTimeZone('Europe/Madrid')).toBe(true);
    expect(isValidTimeZone('Not/AZone')).toBe(false);
    expect(() => parseLocal('2026-02-30T10:00')).toThrow();
    expect(() => parseLocal('2026-01-01T24:00')).toThrow();
  });
});

describe('recurrence', () => {
  it('parses and formats RRULE', () => {
    const rule = parseRRule('FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;COUNT=6');
    expect(rule).toEqual({ freq: 'WEEKLY', interval: 2, byDay: ['MO', 'WE'], count: 6 });
    expect(formatRRule(rule)).toBe('FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;COUNT=6');
    expect(parseRRule('FREQ=DAILY;UNTIL=20260331T235959Z').until).toBe('2026-03-31T23:59:59.000Z');
    expect(() => parseRRule('FREQ=HOURLY')).toThrow();
    expect(() => parseRRule('FREQ=DAILY;BYSETPOS=1')).toThrow();
    expect(() => parseRRule('FREQ=DAILY;COUNT=999999')).toThrow();
    const text = TestBed.inject(I18n);
    expect(describeRule(parseRRule('FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR'), text)).toBe('Every weekday');
    expect(describeRule(parseRRule('FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;COUNT=6'), text)).toBe('Every 2 weeks on Mon, Wed, 6 times');
    expect(describeRule(parseRRule('FREQ=DAILY;UNTIL=20260331T235959Z'), text)).toBe('Every day, until 31 Mar 2026');
    expect(describeRule(null, text)).toBe('Does not repeat');
  });

  it('keeps the wall-clock time of a weekly meeting across DST', () => {
    const e = event({ rrule: { freq: 'WEEKLY', interval: 1 } });
    const occ = expandEvent(e, new Date('2026-03-20T00:00Z'), new Date('2026-04-10T00:00Z'), MADRID);
    expect(occ.map((o) => wallTimeOf(o.start, MADRID).hour)).toEqual([9, 9, 9]);
    expect(occ.map((o) => iso(o.start))).toEqual([
      '2026-03-23T08:00:00.000Z',
      '2026-03-30T07:00:00.000Z',
      '2026-04-06T07:00:00.000Z',
    ]);
    // Seen from New York, the same meeting shifts by an hour around the different DST dates.
    expect(occ.map((o) => wallTimeOf(o.start, NEW_YORK).hour)).toEqual([4, 3, 3]);
  });

  it('expands weekdays, respects COUNT, UNTIL and EXDATE', () => {
    const weekdays = event({ rrule: { freq: 'WEEKLY', interval: 1, byDay: ['MO', 'TU', 'WE', 'TH', 'FR'], count: 7 } });
    const all = expandEvent(weekdays, new Date('2026-03-01Z'), new Date('2026-05-01Z'), MADRID);
    expect(all.map((o) => o.recurrenceId.slice(0, 10))).toEqual([
      '2026-03-23', '2026-03-24', '2026-03-25', '2026-03-26', '2026-03-27', '2026-03-30', '2026-03-31',
    ]);

    const withExdate = { ...weekdays, exdates: ['2026-03-25T09:00'] };
    expect(expandEvent(withExdate, new Date('2026-03-01Z'), new Date('2026-05-01Z'), MADRID)).toHaveLength(6);

    const until = event({ rrule: { freq: 'DAILY', interval: 1, until: '2026-03-25T08:00:00.000Z' } });
    expect(expandEvent(until, new Date('2026-03-01Z'), new Date('2026-05-01Z'), MADRID)).toHaveLength(3);
  });

  it('skips months without the day, and applies overrides', () => {
    const monthly = event({ start: '2026-01-31T10:00', end: '2026-01-31T11:00', rrule: { freq: 'MONTHLY', interval: 1, count: 4 } });
    const occ = expandEvent(monthly, new Date('2026-01-01Z'), new Date('2026-12-31Z'), MADRID);
    expect(occ.map((o) => o.recurrenceId.slice(0, 10))).toEqual(['2026-01-31', '2026-03-31', '2026-05-31', '2026-07-31']);

    const moved = { ...monthly, overrides: { '2026-03-31T10:00': { start: '2026-04-01T15:00', end: '2026-04-01T16:00' } } };
    const third = expandEvent(moved, new Date('2026-03-01Z'), new Date('2026-04-30Z'), MADRID);
    expect(third).toHaveLength(1);
    expect(third[0]!.recurrenceId).toBe('2026-03-31T10:00');
    expect(wallTimeOf(third[0]!.start, MADRID)).toMatchObject({ day: 1, hour: 15 });
  });

  it('expands a long-running daily rule quickly into a far range', () => {
    const daily = event({ start: '2000-01-01T09:00', end: '2000-01-01T09:30', rrule: { freq: 'DAILY', interval: 1 } });
    const occ = expandEvent(daily, new Date('2026-06-01Z'), new Date('2026-06-08Z'), MADRID);
    expect(occ).toHaveLength(7);
    expect(MAX_EXPANSION_STEPS).toBeGreaterThan(1000);
  });

  it('places floating all-day events on the same dates in any zone', () => {
    const allDay = event({ allDay: true, start: '2026-06-10T00:00', end: '2026-06-11T00:00', tzid: null });
    const ny = expandEvent(allDay, new Date('2026-06-01Z'), new Date('2026-06-30Z'), NEW_YORK)[0]!;
    expect(ny.startDate).toBe('2026-06-10');
    expect(wallTimeOf(ny.start, NEW_YORK)).toMatchObject({ day: 10, hour: 0 });
  });
});

const INVITE = [
  'BEGIN:VCALENDAR',
  'VERSION:2.0',
  'METHOD:REQUEST',
  'BEGIN:VTIMEZONE',
  'TZID:Europe/Madrid',
  'END:VTIMEZONE',
  'BEGIN:VEVENT',
  'UID:review-42@example.com',
  'SEQUENCE:1',
  'DTSTART;TZID=Europe/Madrid:20261203T100000',
  'DTEND;TZID=Europe/Madrid:20261203T110000',
  'SUMMARY:Design review\\, onboarding',
  'LOCATION:Room 2',
  'DESCRIPTION:Agenda:\\nslides 4-7',
  'ORGANIZER;CN=Design Lead:mailto:design.lead@example.com',
  'ATTENDEE;CN="Lead, Design";PARTSTAT=ACCEPTED:mailto:design.lead@example.com',
  'ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:you@exam',
  ' ple.com',
  'RRULE:FREQ=WEEKLY;COUNT=3',
  'BEGIN:VALARM',
  'TRIGGER:-PT15M',
  'END:VALARM',
  'END:VEVENT',
  'END:VCALENDAR',
].join('\r\n');

describe('invitation parsing', () => {
  it('reads a meeting request (unfolding, escapes, quoted params, TZID)', () => {
    const result = parseInvite(INVITE);
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    const i = result.invite;
    expect(i).toMatchObject({
      uid: 'review-42@example.com',
      sequence: 1,
      title: 'Design review, onboarding',
      start: '2026-12-03T10:00',
      end: '2026-12-03T11:00',
      tzid: MADRID,
      location: 'Room 2',
      notes: 'Agenda:\nslides 4-7',
      rrule: { freq: 'WEEKLY', interval: 1, count: 3 },
    });
    expect(i.organizer).toEqual({ email: 'design.lead@example.com', name: 'Design Lead', partstat: 'NEEDS-ACTION' });
    expect(i.attendees.map((a) => a.email)).toEqual(['design.lead@example.com', 'you@example.com']);
    expect(i.attendees[0]!.name).toBe('Lead, Design');
  });

  it('supports UTC times, all-day dates and DURATION', () => {
    const utc = parseInvite(INVITE.replace(/DTSTART;TZID=Europe\/Madrid:20261203T100000\r\nDTEND;TZID=Europe\/Madrid:20261203T110000/, 'DTSTART:20261203T090000Z\r\nDURATION:PT1H30M'));
    expect(utc.ok && utc.invite).toMatchObject({ tzid: 'UTC', start: '2026-12-03T09:00', end: '2026-12-03T10:30' });
    const allDay = parseInvite(INVITE.replace(/DTSTART;[^\r]*\r\nDTEND;[^\r]*/, 'DTSTART;VALUE=DATE:20261203'));
    expect(allDay.ok && allDay.invite).toMatchObject({ allDay: true, start: '2026-12-03T00:00', end: '2026-12-04T00:00', tzid: null });
  });

  it('rejects anything unexpected, without throwing', () => {
    const cases: [string, string][] = [
      [INVITE.replace('METHOD:REQUEST', 'METHOD:PUBLISH'), 'not a meeting request'],
      [INVITE.replace('UID:review-42@example.com\r\n', ''), 'missing or invalid UID'],
      [INVITE.replace('TZID=Europe/Madrid:20261203T100000', 'TZID=Nowhere Standard Time:20261203T100000'), 'unknown DTSTART time zone'],
      [INVITE.replace('DTSTART;TZID=Europe/Madrid:20261203T100000', 'DTSTART:2026-12-03 10:00'), 'missing or unsupported DTSTART'],
      [INVITE.replace('DTSTART;TZID=Europe/Madrid:20261203T100000\r\n', ''), 'missing or unsupported DTSTART'],
      [INVITE.replace('END:VEVENT\r\n', ''), 'unbalanced components'],
      [INVITE.replace('RRULE:FREQ=WEEKLY;COUNT=3', 'RRULE:FREQ=SECONDLY'), 'unsupported RRULE'],
      [INVITE.replace('BEGIN:VEVENT', 'BEGIN:VEVENT\r\nX-JUNK'), 'malformed line'],
      ['x'.repeat(ICS_LIMITS.maxBytes + 1), 'too large'],
      [Array.from({ length: ICS_LIMITS.maxLines + 1 }, () => 'X:1').join('\n'), 'too many lines'],
      [INVITE.replace('LOCATION:Room 2', 'LOCATION:' + 'a'.repeat(ICS_LIMITS.maxLineLength + 1)), 'line too long'],
      [INVITE.replace('END:VCALENDAR', 'BEGIN:VEVENT\r\nUID:2\r\nEND:VEVENT\r\nEND:VCALENDAR'), 'more than one event'],
      ['BEGIN:VCALENDAR\r\nBEGIN:A\r\nBEGIN:B\r\nBEGIN:C\r\nBEGIN:D\r\n', 'nesting too deep'],
    ];
    for (const [text, error] of cases) {
      expect(parseInvite(text)).toEqual({ ok: false, error });
    }
  });

  it('strips control and bidi characters from text', () => {
    const r = parseInvite(INVITE.replace('SUMMARY:Design review\\, onboarding', 'SUMMARY:Pay‮exe.pdf\u0007 now'));
    expect(r.ok && r.invite.title).toBe('Payexe.pdf now');
  });
});

describe('InMemoryCalendarStore', () => {
  const NOW = new Date('2026-11-18T14:00:00Z');
  let store: InMemoryCalendarStore;

  beforeEach(() => {
    TestBed.configureTestingModule({
      providers: [
        InMemoryCalendarStore,
        { provide: CLOCK, useValue: () => NOW },
        { provide: DISPLAY_TIME_ZONE, useValue: MADRID },
      ],
    });
    store = TestBed.inject(InMemoryCalendarStore);
  });

  const week = () => visibleOccurrences(store.events(), store.calendars(), new Date('2026-11-16T00:00Z'), new Date('2026-11-23T00:00Z'), MADRID);

  it('creates, updates and deletes events with undo', () => {
    const before = week().length;
    const created = store.create({
      calendarId: 'work-main', title: 'Lunch', allDay: false, start: '2026-11-19T13:00', end: '2026-11-19T14:00',
      tzid: MADRID, rrule: null, location: '', attendees: [], reminders: [10], notes: '',
    });
    expect(week().length).toBe(before + 1);
    const undoUpdate = store.update(created.uid, { ...created, title: 'Team lunch' });
    expect(store.events().find((e) => e.uid === created.uid)?.title).toBe('Team lunch');
    expect(store.events().find((e) => e.uid === created.uid)?.sequence).toBe(1);
    undoUpdate();
    expect(store.events().find((e) => e.uid === created.uid)?.title).toBe('Lunch');
    const undoDelete = store.delete(created.uid);
    expect(week().length).toBe(before);
    undoDelete();
    expect(week().length).toBe(before + 1);
  });

  it('hides calendars, deletes and moves single occurrences', () => {
    const standups = () => week().filter((o) => o.uid === 'standup@example.com');
    expect(standups()).toHaveLength(5);
    store.setVisible('work-team', false);
    expect(standups()).toHaveLength(0);
    store.setVisible('work-team', true);

    const tuesday = standups()[1]!;
    const undo = store.deleteOccurrence('standup@example.com', tuesday.recurrenceId);
    expect(standups()).toHaveLength(4);
    undo();

    store.move('standup@example.com', tuesday.recurrenceId, '2026-11-17T10:00', '2026-11-17T10:15', 'occurrence');
    const moved = standups().find((o) => o.recurrenceId === tuesday.recurrenceId)!;
    expect(wallTimeOf(moved.start, MADRID)).toMatchObject({ hour: 10, minute: 0 });
    expect(standups().filter((o) => wallTimeOf(o.start, MADRID).hour === 9)).toHaveLength(4);

    store.move('standup@example.com', standups()[0]!.recurrenceId, '2026-11-16T08:30', '2026-11-16T08:45', 'series');
    expect(standups().every((o) => wallTimeOf(o.start, MADRID).hour === 8)).toBe(true);
    expect(() => store.move('standup@example.com', standups()[0]!.recurrenceId, '2026-11-16T09:00', '2026-11-16T08:00', 'series')).toThrow();
  });

  it('finds conflicts', () => {
    const budget = store.events().find((e) => e.uid === 'budget-review@example.com')!;
    const start = instantOf(parseLocal(budget.start), MADRID);
    const end = instantOf(parseLocal(budget.end), MADRID);
    const conflicts = findConflicts(store.events(), start, end, MADRID, budget.uid).map((o) => o.event.title);
    expect(conflicts).toContain('Hiring sync');
    expect(conflicts).not.toContain('Q1 budget review');
  });

  it('responds to invitations: adds, keeps newer versions, declines hide the event', () => {
    const result = parseInvite(INVITE);
    if (!result.ok) throw new Error(result.error);
    store.respond(result.invite, 'ACCEPTED', 'work');
    const added = store.events().find((e) => e.uid === 'review-42@example.com')!;
    expect(added).toMatchObject({ calendarId: 'work-main', myResponse: 'ACCEPTED', sequence: 1 });

    store.respond({ ...result.invite, sequence: 0, title: 'Stale copy' }, 'TENTATIVE', 'work');
    expect(store.events().find((e) => e.uid === 'review-42@example.com')).toMatchObject({ title: 'Design review, onboarding', myResponse: 'TENTATIVE' });

    const undo = store.respond(result.invite, 'DECLINED', 'work');
    const range = [new Date('2026-12-01Z'), new Date('2026-12-31Z')] as const;
    expect(visibleOccurrences(store.events(), store.calendars(), ...range, MADRID).some((o) => o.uid === 'review-42@example.com')).toBe(false);
    undo();
    expect(visibleOccurrences(store.events(), store.calendars(), ...range, MADRID).filter((o) => o.uid === 'review-42@example.com')).toHaveLength(3);
  });
});

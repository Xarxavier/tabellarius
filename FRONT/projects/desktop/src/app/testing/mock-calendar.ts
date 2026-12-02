// Demo calendars and events, placed relative to "now" in the display zone. Example domains only.

import { Calendar, CalendarEvent } from '../calendar/models';
import { addDaysLocal, formatLocal, formatLocalDate, wallTimeOf, weekdayIndex } from '../calendar/tz';

export function mockCalendars(): Calendar[] {
  return [
    { id: 'work-main', accountId: 'work', name: 'Calendar', color: '#7aa2ff', visible: true, isDefault: true },
    { id: 'work-team', accountId: 'work', name: 'Team events', color: '#5fd3e8', visible: true, isDefault: false },
    { id: 'personal-main', accountId: 'personal', name: 'Personal', color: '#c39bff', visible: true, isDefault: true },
    { id: 'personal-family', accountId: 'personal', name: 'Family', color: '#ff9fcf', visible: true, isDefault: false },
    { id: 'other-club', accountId: 'other', name: 'Rowing club', color: '#6fe0a8', visible: true, isDefault: true },
  ];
}

const base = {
  exdates: [],
  overrides: {},
  location: '',
  organizer: null,
  attendees: [],
  reminders: [15],
  notes: '',
  sequence: 0,
  myResponse: null,
} as const;

export function mockEvents(now: Date, tz: string): CalendarEvent[] {
  const today = wallTimeOf(now, tz);
  const monday = addDaysLocal({ ...today, hour: 0, minute: 0 }, -weekdayIndex(today));
  const at = (dayOffset: number, hour: number, minute = 0) =>
    formatLocal({ ...addDaysLocal(monday, dayOffset), hour, minute });
  const day = (dayOffset: number) => formatLocalDate(addDaysLocal(monday, dayOffset)) + 'T00:00';

  return [
    {
      ...base,
      uid: 'standup@example.com',
      calendarId: 'work-team',
      title: 'Daily stand-up',
      allDay: false,
      start: at(-14, 9, 30),
      end: at(-14, 9, 45),
      tzid: tz,
      rrule: { freq: 'WEEKLY', interval: 1, byDay: ['MO', 'TU', 'WE', 'TH', 'FR'] },
      location: 'Video call',
    },
    {
      ...base,
      uid: 'budget-review@example.com',
      calendarId: 'work-main',
      title: 'Q1 budget review',
      allDay: false,
      start: at(1, 11, 0),
      end: at(1, 12, 0),
      tzid: tz,
      rrule: null,
      location: 'Room 4',
      attendees: [
        { email: 'finance@example.com', name: 'Finance Team', partstat: 'ACCEPTED' },
        { email: 'you@example.com', name: 'You', partstat: 'ACCEPTED' },
      ],
    },
    {
      ...base,
      uid: 'focus@example.com',
      calendarId: 'work-main',
      title: 'Focus time',
      allDay: false,
      start: at(2, 14, 0),
      end: at(2, 16, 30),
      tzid: tz,
      rrule: null,
      reminders: [],
    },
    {
      ...base,
      uid: 'one-on-one@example.com',
      calendarId: 'work-main',
      title: '1:1 with Team Lead',
      allDay: false,
      start: at(3, 15, 0),
      end: at(3, 15, 30),
      tzid: tz,
      rrule: { freq: 'WEEKLY', interval: 2 },
    },
    {
      ...base,
      uid: 'overlap@example.com',
      calendarId: 'work-team',
      title: 'Hiring sync',
      allDay: false,
      start: at(1, 11, 30),
      end: at(1, 12, 30),
      tzid: tz,
      rrule: null,
    },
    {
      ...base,
      uid: 'offsite@example.com',
      calendarId: 'work-team',
      title: 'Team offsite',
      allDay: true,
      start: day(8),
      end: day(10),
      tzid: null,
      rrule: null,
      location: 'Lakeside venue',
    },
    {
      ...base,
      uid: 'dentist@example.org',
      calendarId: 'personal-main',
      title: 'Dentist',
      allDay: false,
      start: at(2, 8, 0),
      end: at(2, 8, 45),
      tzid: tz,
      rrule: null,
    },
    {
      ...base,
      uid: 'birthday@example.org',
      calendarId: 'personal-family',
      title: 'Grandma’s birthday',
      allDay: true,
      start: day(4),
      end: day(5),
      tzid: null,
      rrule: { freq: 'YEARLY', interval: 1 },
    },
    {
      ...base,
      uid: 'training@club.example.net',
      calendarId: 'other-club',
      title: 'Rowing training',
      allDay: false,
      start: at(-21, 18, 30),
      end: at(-21, 20, 0),
      tzid: tz,
      rrule: { freq: 'WEEKLY', interval: 1, byDay: ['TU', 'TH'] },
      location: 'Boathouse',
    },
    {
      ...base,
      uid: 'regatta@club.example.net',
      calendarId: 'other-club',
      title: 'Regatta',
      allDay: false,
      start: at(5, 7, 0),
      end: at(5, 13, 0),
      tzid: tz,
      rrule: null,
      location: 'River dock',
    },
  ];
}

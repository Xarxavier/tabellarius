import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { MailStore } from '../mail/mail-store';
import { MailboxView } from '../mail/mailbox-view';
import { bodyFromText, Message } from '../mail/models';
import { ReadingSheet } from '../mail/reading-sheet';
import { setUp } from '../testing';
import { InMemoryMailStore } from '../testing/in-memory-mail-store';
import { CalendarStore } from './calendar-store';
import { ICS_LIMITS, Invite, parseInvite } from './ics';
import { instantOf, isValidTimeZone, parseLocal } from './tz';
import { WINDOWS_ZONES } from './windows-zones';

// Synthetic invitations modelled on what Outlook/Exchange, Google Calendar and Apple Calendar
// send (example.com data only).

const crlf = (lines: readonly string[]) => lines.join('\r\n') + '\r\n';

/** Outlook 16 / Exchange: Windows zone name, VTIMEZONE, X-MS-OLK-* and an empty VALARM. */
const OUTLOOK = crlf([
  'BEGIN:VCALENDAR',
  'METHOD:REQUEST',
  'PRODID:-//Microsoft Corporation//Outlook 16.0 MIMEDIR//EN',
  'VERSION:2.0',
  'BEGIN:VTIMEZONE',
  'TZID:Romance Standard Time',
  'BEGIN:STANDARD',
  'DTSTART:16011028T030000',
  'RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10',
  'TZOFFSETFROM:+0200',
  'TZOFFSETTO:+0100',
  'END:STANDARD',
  'BEGIN:DAYLIGHT',
  'DTSTART:16010325T020000',
  'RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3',
  'TZOFFSETFROM:+0100',
  'TZOFFSETTO:+0200',
  'END:DAYLIGHT',
  'END:VTIMEZONE',
  'BEGIN:VEVENT',
  'ORGANIZER;CN="Someone":mailto:someone@example.com',
  'ATTENDEE;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE;CN=you@example.com:mailto:you@example.com',
  'DESCRIPTION;LANGUAGE=en-US:Quarterly planning.\\n\\nAgenda: budget\\, hiring\\; risks.\\n',
  'UID:040000008200E00074C5B7101A82E00800000000A1B2C3D4E5F6A7B8C9D0E1F2A3B4C5D6',
  'SUMMARY;LANGUAGE=en-US:Planning',
  'DTSTART;TZID="Romance Standard Time":20261215T073000',
  'DTEND;TZID="Romance Standard Time":20261215T083000',
  'CLASS:PUBLIC',
  'PRIORITY:5',
  'DTSTAMP:20261201T101500Z',
  'TRANSP:OPAQUE',
  'STATUS:CONFIRMED',
  'SEQUENCE:0',
  'LOCATION;LANGUAGE=en-US:Room 4',
  'X-MICROSOFT-CDO-APPT-SEQUENCE:0',
  'X-MICROSOFT-CDO-BUSYSTATUS:TENTATIVE',
  'X-MICROSOFT-CDO-INTENDEDSTATUS:BUSY',
  'X-MICROSOFT-CDO-ALLDAYEVENT:FALSE',
  'X-MICROSOFT-CDO-IMPORTANCE:1',
  'X-MICROSOFT-CDO-INSTTYPE:0',
  'X-MICROSOFT-DONOTFORWARDMEETING:FALSE',
  'X-MICROSOFT-DISALLOW-COUNTER:FALSE',
  'X-MS-OLK-AUTOFILLLOCATION:FALSE',
  'X-MS-OLK-CONFTYPE:0',
  'X-MS-OLK-SENDER;CN="Someone":mailto:someone@example.com',
  'X-ALT-DESC;FMTTYPE=text/html:<html><body><p>Quarterly planning: see https://example.com/a?b=1;c=2</p></bo',
  ' dy></html>',
  'BEGIN:VALARM',
  'END:VALARM',
  'END:VEVENT',
  'END:VCALENDAR',
]);

/** Google Calendar: UTC times, folded parameters, no VTIMEZONE. */
const GOOGLE = crlf([
  'BEGIN:VCALENDAR',
  'PRODID:-//Google Inc//Google Calendar 70.9054//EN',
  'VERSION:2.0',
  'CALSCALE:GREGORIAN',
  'METHOD:REQUEST',
  'BEGIN:VEVENT',
  'DTSTART:20261215T063000Z',
  'DTEND:20261215T073000Z',
  'DTSTAMP:20261201T101500Z',
  'ORGANIZER;CN=organizer@example.com:mailto:organizer@example.com',
  'UID:abc123def456@example.com',
  'ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=',
  ' TRUE;CN=you@example.com;X-NUM-GUESTS=0:mailto:you@example.com',
  'X-GOOGLE-CONFERENCE:https://meet.example.com/abc-defg-hij',
  'DESCRIPTION:Weekly sync',
  'SEQUENCE:0',
  'STATUS:CONFIRMED',
  'SUMMARY:Sync',
  'TRANSP:OPAQUE',
  'BEGIN:VALARM',
  'ACTION:DISPLAY',
  'DESCRIPTION:This is an event reminder',
  'TRIGGER:-P0DT0H10M0S',
  'END:VALARM',
  'END:VEVENT',
  'END:VCALENDAR',
]);

/** Apple Calendar: a custom TZID defined only by its VTIMEZONE, folded lines, LF line ends. */
const APPLE = [
  'BEGIN:VCALENDAR',
  'METHOD:REQUEST',
  'PRODID:-//Apple Inc.//macOS 15.0//EN',
  'VERSION:2.0',
  'BEGIN:VTIMEZONE',
  'TZID:Custom/Office',
  'BEGIN:DAYLIGHT',
  'DTSTART:19810329T020000',
  'RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU',
  'TZNAME:CEST',
  'TZOFFSETFROM:+0100',
  'TZOFFSETTO:+0200',
  'END:DAYLIGHT',
  'BEGIN:STANDARD',
  'DTSTART:19961027T030000',
  'RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU',
  'TZNAME:CET',
  'TZOFFSETFROM:+0200',
  'TZOFFSETTO:+0100',
  'END:STANDARD',
  'END:VTIMEZONE',
  'BEGIN:VEVENT',
  'UID:9F0E1D2C-3B4A-5968-7766-554433221100',
  'DTSTART;TZID=Custom/Office:20260710T090000',
  'DTEND;TZID=Custom/Office:20260710T100000',
  'SUMMARY:Design re',
  '\tview',
  'DESCRIPTION:Bring the',
  '  mockups.',
  'ORGANIZER;CN="Organizer, Example":mailto:organizer@example.com',
  'ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:you@example.com',
  'SEQUENCE:0',
  'END:VEVENT',
  'END:VCALENDAR',
].join('\n');

const at = (invite: Invite, which: 'start' | 'end') => instantOf(parseLocal(invite[which]), invite.tzid ?? 'UTC').toISOString();

function ok(text: string): Invite {
  const result = parseInvite(text);
  if (!result.ok) throw new Error(result.error);
  return result.invite;
}

describe('real-world invitations', () => {
  it('reads an Outlook invite: quoted Windows TZID, VTIMEZONE, empty VALARM, X-MS-OLK-*', () => {
    const invite = ok(OUTLOOK);
    expect(invite).toMatchObject({
      method: 'REQUEST',
      title: 'Planning',
      location: 'Room 4',
      tzid: 'Europe/Paris', // CLDR territory 001 of "Romance Standard Time"
      start: '2026-12-15T07:30',
      end: '2026-12-15T08:30',
      allDay: false,
      notes: 'Quarterly planning.\n\nAgenda: budget, hiring; risks.',
    });
    expect(at(invite, 'start')).toBe('2026-12-15T06:30:00.000Z');
    expect(at(invite, 'end')).toBe('2026-12-15T07:30:00.000Z');
    expect(invite.organizer).toEqual({ email: 'someone@example.com', name: 'Someone', partstat: 'NEEDS-ACTION' });
    expect(invite.attendees.map((a) => a.email)).toEqual(['you@example.com']);
  });

  it('maps Windows zone names quoted or not, in any case', () => {
    for (const tzid of ['W. Europe Standard Time', '"W. Europe Standard Time"', 'w. europe standard time']) {
      const invite = ok(OUTLOOK.replace(/TZID="Romance Standard Time"/g, `TZID=${tzid}`));
      expect(invite.tzid).toBe('Europe/Berlin');
      expect(at(invite, 'start')).toBe('2026-12-15T06:30:00.000Z');
    }
    const eastern = ok(OUTLOOK.replace(/TZID="Romance Standard Time"/g, 'TZID=Eastern Standard Time'));
    expect(eastern.tzid).toBe('America/New_York');
    expect(at(eastern, 'start')).toBe('2026-12-15T12:30:00.000Z');
  });

  it('embeds every CLDR mapping as a zone the platform knows', () => {
    expect(Object.keys(WINDOWS_ZONES).length).toBeGreaterThan(130);
    expect(Object.values(WINDOWS_ZONES).filter((tz) => !isValidTimeZone(tz))).toEqual([]);
    expect(WINDOWS_ZONES['Romance Standard Time']).toBe('Europe/Paris');
    expect(WINDOWS_ZONES['UTC']).toBe('Etc/UTC');
  });

  it('evaluates a VTIMEZONE when its TZID is not a known name', () => {
    // Outlook's "Customized Time Zone" with the same rules as Romance Standard Time.
    const custom = ok(OUTLOOK.replace(/Romance Standard Time/g, 'Customized Time Zone'));
    expect(custom.tzid).toBe('UTC');
    expect(custom.start).toBe('2026-12-15T06:30');
    expect(custom.end).toBe('2026-12-15T07:30');
    // Summer time comes from the DAYLIGHT observance.
    const summer = ok(OUTLOOK.replace(/Romance Standard Time/g, 'Customized Time Zone').replace(/20261215T0/g, '20260715T0'));
    expect(summer.start).toBe('2026-07-15T05:30');
  });

  it('reads an Apple invite: custom TZID with its own rules, folded lines, LF endings', () => {
    const invite = ok(APPLE);
    expect(invite.title).toBe('Design review');
    expect(invite.notes).toBe('Bring the mockups.');
    expect(invite.organizer?.name).toBe('Organizer, Example');
    expect(at(invite, 'start')).toBe('2026-07-10T07:00:00.000Z'); // 09:00 CEST
    expect(at(invite, 'end')).toBe('2026-07-10T08:00:00.000Z');
    const winter = ok(APPLE.replace(/20260710T/g, '20260110T'));
    expect(at(winter, 'start')).toBe('2026-01-10T08:00:00.000Z'); // 09:00 CET
  });

  it('prefers the platform zone when a VTIMEZONE names an IANA zone or carries X-LIC-LOCATION', () => {
    const named = ok(APPLE.replace(/Custom\/Office/g, 'Europe/Madrid'));
    expect(named.tzid).toBe('Europe/Madrid');
    expect(named.start).toBe('2026-07-10T09:00');
    const located = ok(APPLE.replace('TZID:Custom/Office', 'TZID:Custom/Office\nX-LIC-LOCATION:Europe/Madrid'));
    expect(located.tzid).toBe('Europe/Madrid');
    const vendor = ok(APPLE.replace(/Custom\/Office/g, '/example.org/20050126_1/Europe/Madrid'));
    expect(vendor.tzid).toBe('Europe/Madrid');
  });

  it('reads a Google invite in UTC', () => {
    const invite = ok(GOOGLE);
    expect(invite).toMatchObject({ tzid: 'UTC', start: '2026-12-15T06:30', end: '2026-12-15T07:30', title: 'Sync', notes: 'Weekly sync' });
    expect(invite.attendees[0]).toMatchObject({ email: 'you@example.com', partstat: 'NEEDS-ACTION' });
  });

  it('reads all-day events (VALUE=DATE and Outlook midnights) and floating times', () => {
    const allDay = ok(GOOGLE.replace('DTSTART:20261215T063000Z', 'DTSTART;VALUE=DATE:20261215').replace('DTEND:20261215T073000Z', 'DTEND;VALUE=DATE:20261216'));
    expect(allDay).toMatchObject({ allDay: true, tzid: null, start: '2026-12-15T00:00', end: '2026-12-16T00:00' });
    const outlookAllDay = ok(
      OUTLOOK.replace('20261215T073000', '20261215T000000')
        .replace('20261215T083000', '20261216T000000')
        .replace('X-MICROSOFT-CDO-ALLDAYEVENT:FALSE', 'X-MICROSOFT-CDO-ALLDAYEVENT:TRUE'),
    );
    expect(outlookAllDay).toMatchObject({ allDay: true, tzid: null, start: '2026-12-15T00:00', end: '2026-12-16T00:00' });
    const floating = ok(GOOGLE.replace('DTSTART:20261215T063000Z', 'DTSTART:20261215T093000').replace('DTEND:20261215T073000Z', 'DTEND:20261215T100000'));
    expect(floating).toMatchObject({ allDay: false, tzid: null, start: '2026-12-15T09:30', end: '2026-12-15T10:00' });
  });

  it('converts a DTEND in another zone to the start zone', () => {
    const invite = ok(GOOGLE.replace('DTEND:20261215T073000Z', 'DTEND;TZID=Europe/Madrid:20261215T083000'));
    expect(invite).toMatchObject({ tzid: 'UTC', start: '2026-12-15T06:30', end: '2026-12-15T07:30' });
  });

  it('reads cancellations and replies', () => {
    expect(ok(OUTLOOK.replace('METHOD:REQUEST', 'METHOD:CANCEL')).method).toBe('CANCEL');
    const reply = ok(GOOGLE.replace('METHOD:REQUEST', 'METHOD:REPLY').replace('PARTSTAT=NEEDS-ACTION', 'PARTSTAT=ACCEPTED'));
    expect(reply.method).toBe('REPLY');
    expect(reply.attendees[0]!.partstat).toBe('ACCEPTED');
  });

  it('uses the master event of a series and tolerates its exceptions', () => {
    const series = GOOGLE.replace('SEQUENCE:0', 'SEQUENCE:0\r\nRRULE:FREQ=WEEKLY;COUNT=4').replace(
      'END:VCALENDAR',
      crlf([
        'BEGIN:VEVENT',
        'UID:abc123def456@example.com',
        'RECURRENCE-ID:20261222T063000Z',
        'DTSTART:20261222T080000Z',
        'DTEND:20261222T090000Z',
        'SUMMARY:Sync (moved)',
        'END:VEVENT',
        'END:VCALENDAR',
      ]).trimEnd(),
    );
    const exceptionFirst = series.replace(/(BEGIN:VEVENT[\s\S]*?END:VEVENT\r\n)(BEGIN:VEVENT[\s\S]*?END:VEVENT\r\n)/, '$2$1');
    for (const text of [series, exceptionFirst]) {
      const invite = ok(text);
      expect(invite).toMatchObject({ title: 'Sync', start: '2026-12-15T06:30', rrule: { freq: 'WEEKLY', count: 4 } });
    }
    // A lone exception (an invitation to one changed occurrence) is read as a single event.
    const lone = ok(series.replace(/BEGIN:VEVENT[\s\S]*?END:VEVENT\r\n/, ''));
    expect(lone).toMatchObject({ title: 'Sync (moved)', start: '2026-12-22T08:00', rrule: null });
  });

  it('keeps long descriptions and ignores oversized X- properties', () => {
    const long = 'x'.repeat(ICS_LIMITS.maxLineLength + 10);
    const invite = ok(OUTLOOK.replace('DESCRIPTION;LANGUAGE=en-US:Quarterly planning.', `DESCRIPTION;LANGUAGE=en-US:${long}`).replace('X-MS-OLK-CONFTYPE:0', `X-MS-OLK-CONFTYPE:${long}`));
    expect(invite.notes.startsWith('xxxx')).toBe(true);
  });

  it('names the property that failed', () => {
    expect(parseInvite(OUTLOOK.replace(/TZID="Romance Standard Time":20261215T073000/, 'TZID="Atlantis Time":20261215T073000'))).toEqual({
      ok: false,
      error: 'unknown DTSTART time zone',
    });
    expect(parseInvite(OUTLOOK.replace(/TZID="Romance Standard Time":20261215T083000/, 'TZID="Atlantis Time":20261215T083000'))).toEqual({
      ok: false,
      error: 'unknown DTEND time zone',
    });
    expect(parseInvite(OUTLOOK.replace(/Romance Standard Time/g, 'Odd Zone').replace('FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10', 'FREQ=MONTHLY;BYDAY=-1SU'))).toEqual({
      ok: false,
      error: 'unsupported VTIMEZONE',
    });
    expect(parseInvite(OUTLOOK.replace('METHOD:REQUEST', 'METHOD:PUBLISH'))).toEqual({ ok: false, error: 'not a meeting request' });
  });
});

describe('an Outlook invitation sent as a single text/calendar part', () => {
  beforeEach(() => setUp());
  afterEach(() => TestBed.inject(ToastService).clear());

  it('shows the description as body and the RSVP card at the right local time', async () => {
    const store = TestBed.inject(MailStore) as InMemoryMailStore;
    const base = store.messages()[0]!;
    // What the Rust inspection returns for it: body from DESCRIPTION, no attachments, the invite.
    const message: Message = {
      ...base,
      id: 'outlook-single-part',
      subject: 'Planning',
      body: bodyFromText('Quarterly planning.\n\nAgenda: budget, hiring; risks.'),
      attachments: [],
      images: [],
      security: null,
      verified: true,
      trustedSender: false,
      invite: OUTLOOK,
    };
    store['all'].update((list) => [message, ...list]);
    const view = TestBed.inject(MailboxView);
    const fixture = TestBed.createComponent(ReadingSheet);
    view.selectedId.set(message.id);
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(root.textContent).toContain('Agenda: budget, hiring; risks.');
    const card = root.querySelector('tab-invite-card')!;
    expect(card.textContent).toContain('MEETING INVITATION');
    expect(card.textContent).toContain('Planning');
    expect(card.textContent).toContain('07:30 – 08:30'); // Europe/Madrid display zone
    expect(card.textContent).not.toContain('organizer’s zone'); // Paris keeps Madrid's clock
    expect(card.querySelector('.unreadable')).toBeNull();
    expect([...card.querySelectorAll('button')].some((b) => b.textContent?.includes('Accept'))).toBe(true);
    expect(TestBed.inject(CalendarStore).events().some((e) => e.title === 'Planning')).toBe(false);
  });

  it('shows a cancellation without RSVP buttons', async () => {
    const store = TestBed.inject(MailStore) as InMemoryMailStore;
    const message: Message = { ...store.messages()[0]!, id: 'outlook-cancel', security: null, trustedSender: false, invite: OUTLOOK.replace('METHOD:REQUEST', 'METHOD:CANCEL') };
    store['all'].update((list) => [message, ...list]);
    TestBed.inject(MailboxView).selectedId.set(message.id);
    const fixture = TestBed.createComponent(ReadingSheet);
    await fixture.whenStable();
    const card = (fixture.nativeElement as HTMLElement).querySelector('tab-invite-card')!;
    expect(card.textContent).toContain('MEETING CANCELLED');
    expect(card.textContent).toContain('The organizer cancelled this meeting');
    expect(card.querySelectorAll('button')).toHaveLength(0);
  });
});

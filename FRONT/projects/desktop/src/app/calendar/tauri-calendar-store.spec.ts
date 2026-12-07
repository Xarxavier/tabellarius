import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { CLOCK } from '../mail/mail-store';
import { UNDO_WINDOW_MS } from '../mail/tauri-mail-store';
import { TauriBridge } from '../tauri-bridge';
import { TEST_NOW } from '../testing';
import { FakeTauriBridge } from '../testing/fake-tauri-bridge';
import { CalendarStore, DISPLAY_TIME_ZONE } from './calendar-store';
import { Calendar, CalendarEvent, EventDraft } from './models';
import { fromProvider, ProviderEvent, TauriCalendarStore } from './tauri-calendar-store';

const UNDO_MS = 20;
const DAY_MS = 86_400_000;
const settle = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms));

const CALENDAR: Calendar = { id: 'c1', accountId: 'a1', name: 'Work', color: '#7aa2ff', visible: true, isDefault: true };

function event(partial: Partial<CalendarEvent> = {}): CalendarEvent {
  return {
    uid: 'ev1',
    calendarId: 'c1',
    title: 'Standup',
    allDay: false,
    start: '2026-11-18T09:00',
    end: '2026-11-18T09:30',
    tzid: 'UTC',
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

describe('TauriCalendarStore', () => {
  let bridge: FakeTauriBridge;
  let events: CalendarEvent[];

  async function setUp(): Promise<CalendarStore> {
    TestBed.configureTestingModule({
      providers: [
        { provide: TauriBridge, useValue: bridge },
        { provide: CalendarStore, useClass: TauriCalendarStore },
        { provide: UNDO_WINDOW_MS, useValue: UNDO_MS },
        { provide: CLOCK, useValue: () => TEST_NOW },
      ],
    });
    const store = TestBed.inject(CalendarStore);
    store.ensureRange(TEST_NOW, TEST_NOW);
    await settle();
    return store;
  }

  const find = (store: CalendarStore, uid: string) => store.events().find((e) => e.uid === uid);

  beforeEach(() => {
    bridge = new FakeTauriBridge();
    events = [event()];
    bridge.handlers['calendar_load'] = () => ({ calendars: [CALENDAR], events });
  });

  afterEach(() => TestBed.inject(ToastService).clear());

  it('loads nothing until a view asks for dates', async () => {
    TestBed.configureTestingModule({
      providers: [
        { provide: TauriBridge, useValue: bridge },
        { provide: CalendarStore, useClass: TauriCalendarStore },
        { provide: CLOCK, useValue: () => TEST_NOW },
      ],
    });
    TestBed.inject(CalendarStore);
    bridge.emit('calendar://changed');
    await settle();
    expect(bridge.callsOf('calendar_load')).toEqual([]);
  });

  it('loads a window around the first dates asked for', async () => {
    const store = await setUp();
    const [args] = bridge.callsOf('calendar_load');
    expect(new Date(args!['from'] as string).getTime()).toBe(TEST_NOW.getTime() - 60 * DAY_MS);
    expect(new Date(args!['to'] as string).getTime()).toBe(TEST_NOW.getTime() + 180 * DAY_MS);
    expect(store.calendars()).toEqual([CALENDAR]);
    expect(store.events().map((e) => e.uid)).toEqual(['ev1']);
  });

  it('loads again only when the calendar shows dates outside the window', async () => {
    const store = await setUp();
    store.ensureRange(new Date(TEST_NOW.getTime() + 7 * DAY_MS), new Date(TEST_NOW.getTime() + 14 * DAY_MS));
    expect(bridge.callsOf('calendar_load').length).toBe(1);
    store.ensureRange(new Date(TEST_NOW.getTime() + 400 * DAY_MS), new Date(TEST_NOW.getTime() + 407 * DAY_MS));
    expect(bridge.callsOf('calendar_load').length).toBe(2);
  });

  it('keeps calendar visibility as local state across reloads', async () => {
    const store = await setUp();
    store.setVisible('c1', false);
    bridge.emit('calendar://changed');
    await settle();
    expect(store.calendars()[0]!.visible).toBe(false);
  });

  it('moves at once; undo moves back; a failed move is reverted', async () => {
    bridge.handlers['calendar_move'] = (args) => event({ start: args['start'] as string, end: args['end'] as string });
    const store = await setUp();
    const undo = store.move('ev1', '2026-11-18T09:00', '2026-11-18T10:00', '2026-11-18T10:30', 'occurrence');
    expect(find(store, 'ev1')!.start).toBe('2026-11-18T10:00');
    await settle();
    undo();
    expect(find(store, 'ev1')!.start).toBe('2026-11-18T09:00');
    await settle();
    expect(bridge.callsOf('calendar_move')).toEqual([
      { uid: 'ev1', start: '2026-11-18T10:00', end: '2026-11-18T10:30', tzid: 'UTC', calendarId: 'c1', startUtc: '2026-11-18T10:00:00.000Z', endUtc: '2026-11-18T10:30:00.000Z' },
      { uid: 'ev1', start: '2026-11-18T09:00', end: '2026-11-18T09:30', tzid: 'UTC', calendarId: 'c1', startUtc: '2026-11-18T09:00:00.000Z', endUtc: '2026-11-18T09:30:00.000Z' },
    ]);

    bridge.fail('calendar_move', 'Calendar is read-only');
    store.move('ev1', '2026-11-18T09:00', '2026-11-18T11:00', '2026-11-18T11:30', 'series');
    await settle();
    expect(find(store, 'ev1')!.start).toBe('2026-11-18T09:00');
    expect(TestBed.inject(ToastService).toasts().map((t) => t.message)).toContain('Couldn’t move the event: Calendar is read-only');
  });

  it('deletes when the undo window has passed; undo cancels', async () => {
    const store = await setUp();
    const undo = store.delete('ev1');
    expect(find(store, 'ev1')).toBeUndefined();
    undo();
    expect(find(store, 'ev1')).toBeDefined();
    await settle(UNDO_MS + 10);
    expect(bridge.callsOf('calendar_delete')).toEqual([]);

    store.deleteOccurrence('ev1', '2026-11-18T09:00');
    await settle(UNDO_MS + 10);
    expect(bridge.callsOf('calendar_delete')).toEqual([{ uid: 'ev1' }]);
  });

  it('creates with a temporary uid, then uses the provider’s', async () => {
    bridge.handlers['calendar_create'] = (args) => ({ ...event(), ...(args['draft'] as EventDraft), uid: 'provider-1' });
    const store = await setUp();
    const draft: EventDraft = {
      calendarId: 'c1',
      title: 'Lunch',
      allDay: false,
      start: '2026-11-19T13:00',
      end: '2026-11-19T14:00',
      tzid: 'UTC',
      rrule: null,
      location: '',
      attendees: [],
      reminders: [],
      notes: '',
    };
    const created = store.create(draft);
    expect(find(store, created.uid)!.title).toBe('Lunch');
    await settle();
    expect(find(store, created.uid)).toBeUndefined();
    expect(find(store, 'provider-1')!.title).toBe('Lunch');
    // The editor's undo holds the temporary uid.
    store.delete(created.uid);
    await settle(UNDO_MS + 10);
    expect(bridge.callsOf('calendar_delete')).toEqual([{ uid: 'provider-1' }]);
  });

  describe('in the event’s own zone (Europe/Madrid)', () => {
    // 10:00–11:00 Madrid in winter (UTC+1), as the desktop side sends it: UTC plus the zone.
    const madrid = (partial: Partial<CalendarEvent> = {}) =>
      ({
        ...event({ uid: 'm1', start: '2026-12-01T09:00', end: '2026-12-01T10:00', tzid: 'UTC', ...partial }),
        originalTimeZone: 'Romance Standard Time',
      }) as CalendarEvent;

    beforeEach(() => TestBed.configureTestingModule({ providers: [{ provide: DISPLAY_TIME_ZONE, useValue: 'Europe/Madrid' }] }));

    it('shows provider events on their own zone’s wall clock, also after the DST change', async () => {
      events = [madrid(), madrid({ uid: 'm2', start: '2026-03-29T07:00', end: '2026-03-29T08:00' })];
      const store = await setUp();
      expect(find(store, 'm1')).toMatchObject({ start: '2026-12-01T10:00', end: '2026-12-01T11:00', tzid: 'Europe/Madrid' });
      expect(find(store, 'm2')).toMatchObject({ start: '2026-03-29T09:00', end: '2026-03-29T10:00', tzid: 'Europe/Madrid' });
      expect(find(store, 'm1')).not.toHaveProperty('originalTimeZone');
      // Shown elsewhere, a Windows name maps to CLDR's zone for it; unknown names stay in UTC.
      expect(fromProvider(madrid() as ProviderEvent, 'America/New_York')).toMatchObject({ tzid: 'Europe/Paris', start: '2026-12-01T10:00' });
      expect(fromProvider({ ...madrid(), originalTimeZone: 'tzone://Microsoft/Custom' } as ProviderEvent)).toMatchObject({ tzid: 'UTC', start: '2026-12-01T09:00' });
    });

    it('moves and resizes keep the event’s zone and calendar', async () => {
      events = [madrid()];
      bridge.handlers['calendar_move'] = () => madrid({ start: '2026-03-29T08:00', end: '2026-03-29T09:00' });
      const store = await setUp();
      store.move('m1', '2026-12-01T10:00', '2026-03-29T10:00', '2026-03-29T11:00', 'occurrence');
      await settle();
      store.move('m1', '2026-03-29T10:00', '2026-03-29T10:00', '2026-03-29T11:30', 'occurrence');
      await settle();
      expect(bridge.callsOf('calendar_move')).toEqual([
        { uid: 'm1', start: '2026-03-29T10:00', end: '2026-03-29T11:00', tzid: 'Europe/Madrid', calendarId: 'c1', startUtc: '2026-03-29T08:00:00.000Z', endUtc: '2026-03-29T09:00:00.000Z' },
        { uid: 'm1', start: '2026-03-29T10:00', end: '2026-03-29T11:30', tzid: 'Europe/Madrid', calendarId: 'c1', startUtc: '2026-03-29T08:00:00.000Z', endUtc: '2026-03-29T09:30:00.000Z' },
      ]);
      expect(find(store, 'm1')).toMatchObject({ start: '2026-03-29T10:00', tzid: 'Europe/Madrid', calendarId: 'c1' });
    });

    it('updates send the instants with the zone; all-day events are written in the display zone', async () => {
      events = [madrid()];
      bridge.handlers['calendar_update'] = () => madrid();
      bridge.handlers['calendar_create'] = () => event({ uid: 'h1', allDay: true, tzid: null, start: '2026-12-24T00:00', end: '2026-12-25T00:00' });
      const store = await setUp();
      const existing = find(store, 'm1')!;
      store.update('m1', { ...existing, title: 'Moved', start: '2026-12-01T12:00', end: '2026-12-01T13:00' });
      await settle();
      expect(bridge.callsOf('calendar_update')[0]!['draft']).toMatchObject({
        tzid: 'Europe/Madrid',
        start: '2026-12-01T12:00',
        startUtc: '2026-12-01T11:00:00.000Z',
        endUtc: '2026-12-01T12:00:00.000Z',
      });
      store.create({ ...existing, allDay: true, tzid: null, start: '2026-12-24T00:00', end: '2026-12-25T00:00' });
      await settle();
      const draft = bridge.callsOf('calendar_create')[0]!['draft'] as Record<string, unknown>;
      expect(draft).toMatchObject({ allDay: true, tzid: 'Europe/Madrid', start: '2026-12-24T00:00' });
      expect(draft).not.toHaveProperty('startUtc');
    });

    it('reloads an event changed elsewhere instead of keeping the local copy', async () => {
      events = [madrid()];
      bridge.handlers['calendar_update'] = () => {
        throw { code: 'tabMailConflict', message: 'The item changed elsewhere in the meantime; it was reloaded, try again.' };
      };
      const store = await setUp();
      const loads = bridge.callsOf('calendar_load').length;
      events = [madrid({ title: 'Changed in Outlook' })];
      store.update('m1', { ...find(store, 'm1')!, title: 'Mine' });
      await settle();
      await settle();
      expect(bridge.callsOf('calendar_load').length).toBe(loads + 1);
      expect(find(store, 'm1')!.title).toBe('Changed in Outlook');
      expect(TestBed.inject(ToastService).toasts().map((t) => t.message).join(' ')).toContain('changed elsewhere');
    });

    it('invitations cannot be changed or moved', async () => {
      events = [madrid({ myResponse: 'ACCEPTED', organizer: { email: 'lead@example.com', partstat: 'ACCEPTED' } })];
      const store = await setUp();
      const before = find(store, 'm1')!;
      store.move('m1', before.start, '2026-12-01T12:00', '2026-12-01T13:00', 'occurrence');
      store.update('m1', { ...before, title: 'Mine now' });
      await settle();
      expect(find(store, 'm1')).toEqual(before);
      expect(bridge.callsOf('calendar_move')).toEqual([]);
      expect(bridge.callsOf('calendar_update')).toEqual([]);
      expect(TestBed.inject(ToastService).toasts().map((t) => t.message)).toContain('Only the organizer can change this event');
    });
  });
});

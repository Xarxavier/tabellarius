import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { MailStore } from '../mail/mail-store';
import { setUp } from '../testing';
import { CalendarActions } from './calendar-actions';
import { CalendarStore } from './calendar-store';
import { CalendarView } from './calendar-view';
import { EventEditor, MAX_OCCURRENCES, ruleFromChoice } from './event-editor';
import { InviteCard } from './invite-card';
import { layoutDay } from './layout';
import { CalendarEvent, Occurrence } from './models';
import { TimeGrid } from './time-grid';
import { wallTimeOf } from './tz';

const fake = (key: string): Occurrence => ({ key } as unknown as Occurrence);

describe('calendar layout and editor rules', () => {
  it('packs overlapping events into columns per cluster', () => {
    const placed = layoutDay([
      { occurrence: fake('a'), top: 540, bottom: 600 },
      { occurrence: fake('b'), top: 570, bottom: 630 },
      { occurrence: fake('c'), top: 600, bottom: 660 },
      { occurrence: fake('d'), top: 720, bottom: 780 },
    ]);
    const by = Object.fromEntries(placed.map((p) => [p.occurrence.key, p]));
    expect([by['a']!.column, by['b']!.column, by['c']!.column]).toEqual([0, 1, 0]);
    expect(by['a']!.columns).toBe(2);
    expect(by['d']).toMatchObject({ column: 0, columns: 1 });
  });

  it('turns editor choices into RRULEs', () => {
    expect(ruleFromChoice('none', 1, 'never', 0, '')).toBeNull();
    expect(ruleFromChoice('WEEKDAYS', 3, 'count', 10, '')).toEqual({
      freq: 'WEEKLY',
      interval: 1,
      byDay: ['MO', 'TU', 'WE', 'TH', 'FR'],
      count: 10,
    });
    expect(ruleFromChoice('MONTHLY', 2, 'until', 0, '2027-01-31')).toEqual({
      freq: 'MONTHLY',
      interval: 2,
      until: '2027-01-31T23:59:59.000Z',
    });
  });

  it('caps numbered series at the provider’s limit (999), like the desktop side', () => {
    expect(MAX_OCCURRENCES).toBe(999);
    expect(ruleFromChoice('DAILY', 1, 'count', 5000, '')?.count).toBe(999);
  });
});

describe('calendar view and interactions', () => {
  let mail: MailStore;
  let calendar: CalendarStore;
  let view: CalendarView;

  beforeEach(() => {
    mail = setUp();
    calendar = TestBed.inject(CalendarStore);
    view = TestBed.inject(CalendarView);
  });

  afterEach(() => TestBed.inject(ToastService).clear());

  it('computes ranges for each view and pages through them', () => {
    view.goTo('2026-11-18'); // a Wednesday
    view.setView('week');
    expect(view.range()).toEqual({ start: '2026-11-16', end: '2026-11-23' });
    view.setView('workweek');
    expect(view.days()).toHaveLength(5);
    view.setView('month');
    expect(view.range().start).toBe('2026-10-26');
    expect(view.days()).toHaveLength(42);
    view.page(1);
    expect(view.anchor()).toBe('2026-12-01');
    view.setView('day');
    view.page(-1);
    expect(view.anchor()).toBe('2026-11-30');
  });

  it('moves an event with the keyboard (Alt+Arrow) and undoes it', async () => {
    view.goTo('2026-11-18');
    view.setView('week');
    const fixture = TestBed.createComponent(TimeGrid);
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    const budget = root.querySelector<HTMLElement>('[data-key^="budget-review@example.com"]')!;
    expect(budget).not.toBeNull();
    budget.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', altKey: true, bubbles: true }));
    const moved = calendar.events().find((e) => e.uid === 'budget-review@example.com')!;
    expect(moved.start.slice(11)).toBe('11:15');
    expect(moved.end.slice(11)).toBe('12:15');

    await fixture.whenStable();
    const again = root.querySelector<HTMLElement>('[data-key^="budget-review@example.com"]')!;
    expect(again.getAttribute('aria-label')).toContain('11:15');
    again.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', altKey: true, shiftKey: true, bubbles: true }));
    expect(calendar.events().find((e) => e.uid === 'budget-review@example.com')!.end.slice(11)).toBe('12:30');

    const toasts = TestBed.inject(ToastService);
    toasts.undo(toasts.toasts().at(-1)!.id);
    expect(calendar.events().find((e) => e.uid === 'budget-review@example.com')!.end.slice(11)).toBe('12:15');
  });

  it('shows the now-line and today column in the time grid', async () => {
    view.goToday();
    const fixture = TestBed.createComponent(TimeGrid);
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(root.querySelector('.col.today .now')).not.toBeNull();
    expect(root.querySelectorAll('.col')).toHaveLength(7);
  });

  it('answers a trusted invitation from the reading sheet card', async () => {
    const message = mail.messages().find((m) => m.subject.startsWith('Invitation: Design review'))!;
    const fixture = TestBed.createComponent(InviteCard);
    fixture.componentRef.setInput('message', message);
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(root.textContent).toContain('MEETING INVITATION · SERIES');
    expect(root.textContent).toContain('Every week, 3 times');
    expect(calendar.events().some((e) => e.uid === 'design-review-onboarding@example.com')).toBe(false);

    const accept = [...root.querySelectorAll('button')].find((b) => b.textContent?.includes('Accept'))!;
    accept.click();
    await fixture.whenStable();
    const added = calendar.events().find((e) => e.uid === 'design-review-onboarding@example.com')!;
    expect(added).toMatchObject({ calendarId: 'work-main', myResponse: 'ACCEPTED', tzid: 'UTC' });
    expect(root.textContent).toContain('ACCEPTED');
    expect(wallTimeOf(new Date(added.start.replace('T', ' ') + 'Z'), 'UTC').hour).toBe(9);
  });

  it('never offers RSVP for an invitation in a message flagged by security', async () => {
    const message = mail.messages().find((m) => m.subject === 'Invitation: Account verification call')!;
    const fixture = TestBed.createComponent(InviteCard);
    fixture.componentRef.setInput('message', message);
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(root.querySelector('.invite.locked')).not.toBeNull();
    expect(root.textContent).toContain('It was not added to your calendar');
    expect([...root.querySelectorAll('button')].some((b) => b.textContent?.includes('Accept'))).toBe(false);
    expect(calendar.events().some((e) => e.uid === 'verify-call-7731@calendar.example.net')).toBe(false);
  });

  it('explains an invitation that cannot be read safely', async () => {
    const message = { ...mail.messages()[0]!, invite: 'BEGIN:VCALENDAR\r\nMETHOD:PUBLISH\r\nEND:VCALENDAR' };
    const fixture = TestBed.createComponent(InviteCard);
    fixture.componentRef.setInput('message', message);
    await fixture.whenStable();
    expect((fixture.nativeElement as HTMLElement).textContent).toContain('could not be read safely (not a meeting request)');
  });

  /** A single occurrence of an event, as the views hand it to actions and the editor. */
  const occurrenceOf = (event: CalendarEvent): Occurrence => ({
    key: `${event.uid}|${event.start}`,
    uid: event.uid,
    recurrenceId: event.start,
    start: new Date(`${event.start}:00Z`),
    end: new Date(`${event.end}:00Z`),
    allDay: false,
    event,
  });

  it('keeps invitations read-only: no moves, no edits, only the organizer changes them', async () => {
    const message = mail.messages().find((m) => m.subject.startsWith('Invitation: Design review'))!;
    const card = TestBed.createComponent(InviteCard);
    card.componentRef.setInput('message', message);
    await card.whenStable();
    [...(card.nativeElement as HTMLElement).querySelectorAll('button')].find((b) => b.textContent?.includes('Accept'))!.click();
    const invited = calendar.events().find((e) => e.uid === 'design-review-onboarding@example.com')!;
    const occurrence = occurrenceOf(invited);

    TestBed.inject(CalendarActions).shift(occurrence, 15, 15);
    expect(calendar.events().find((e) => e.uid === invited.uid)!.start).toBe(invited.start);
    expect(TestBed.inject(ToastService).toasts().map((t) => t.message)).toContain('Only the organizer can change this event');

    const fixture = TestBed.createComponent(EventEditor);
    fixture.componentRef.setInput('request', { mode: 'edit', occurrence });
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(root.textContent).toContain('Only the organizer can change this event.');
    expect(root.querySelector<HTMLFieldSetElement>('fieldset.fields')!.disabled).toBe(true);
    expect([...root.querySelectorAll('button')].some((b) => b.textContent?.includes('Save'))).toBe(false);
  });

  it('edits one occurrence of a provider series without offering a repetition of its own', async () => {
    const event = { ...calendar.events().find((e) => !e.rrule && !e.allDay)!, seriesUid: 'acc|master' };
    const fixture = TestBed.createComponent(EventEditor);
    fixture.componentRef.setInput('request', { mode: 'edit', occurrence: occurrenceOf(event) });
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(root.textContent).toContain('changes apply to this occurrence only');
    expect(root.querySelector('#ev-rep')).toBeNull();
    expect(root.querySelector<HTMLFieldSetElement>('fieldset.fields')!.disabled).toBe(false);
  });

  it('keeps partly received notes and attendees read-only, and warns before notes become plain text', async () => {
    const base = calendar.events().find((e) => !e.rrule && !e.allDay)!;
    const partial = { ...base, notes: 'Agenda (preview)', notesComplete: false, attendeesComplete: false, attendees: [{ email: 'ana@example.com', partstat: 'ACCEPTED' as const, role: 'optional' as const }] };
    const fixture = TestBed.createComponent(EventEditor);
    fixture.componentRef.setInput('request', { mode: 'edit', occurrence: occurrenceOf(partial) });
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(root.querySelector<HTMLTextAreaElement>('#ev-notes')!.readOnly).toBe(true);
    expect(root.querySelector<HTMLInputElement>('#ev-att')!.readOnly).toBe(true);
    expect(root.textContent).toContain('Only part of these notes is shown');
    expect(root.textContent).toContain('too many attendees');

    const complete = { ...base, notes: 'Agenda', notesComplete: true };
    const editor = TestBed.createComponent(EventEditor);
    editor.componentRef.setInput('request', { mode: 'edit', occurrence: occurrenceOf(complete) });
    await editor.whenStable();
    const el = editor.nativeElement as HTMLElement;
    expect(el.textContent).not.toContain('plain text');
    const notes = el.querySelector<HTMLTextAreaElement>('#ev-notes')!;
    expect(notes.readOnly).toBe(false);
    notes.value = 'Agenda, edited';
    notes.dispatchEvent(new Event('input'));
    await editor.whenStable();
    expect(el.textContent).toContain('Saving replaces the notes with plain text');
  });
});

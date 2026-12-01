import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { MailStore } from '../mail/mail-store';
import { setUp } from '../testing';
import { CalendarStore } from './calendar-store';
import { CalendarView } from './calendar-view';
import { ruleFromChoice } from './event-editor';
import { InviteCard } from './invite-card';
import { layoutDay } from './layout';
import { Occurrence } from './models';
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
});

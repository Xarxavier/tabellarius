import { computed, inject, Injectable, signal } from '@angular/core';

import { CLOCK } from '../mail/mail-store';
import { CalendarStore, visibleOccurrences } from './calendar-store';
import { DISPLAY_TIME_ZONE } from './in-memory-calendar-store';
import { Occurrence } from './models';
import { addDaysToDate, localDateOf, parseLocal, startOfLocalDay, weekdayIndex, wallTimeOf, DATE_LOCALE } from './tz';

export type CalendarViewKind = 'day' | 'workweek' | 'week' | 'month' | 'agenda';

export const VIEW_LABELS: Record<CalendarViewKind, string> = {
  day: 'Day',
  workweek: 'Work week',
  week: 'Week',
  month: 'Month',
  agenda: 'Agenda',
};

/** Days shown by the agenda view. */
export const AGENDA_DAYS = 30;

/** What the event sheet opens with. */
export type EditorRequest =
  | { readonly mode: 'create'; readonly start: string; readonly end: string; readonly allDay: boolean }
  | { readonly mode: 'edit'; readonly occurrence: Occurrence };

const MONTH_FORMAT = new Intl.DateTimeFormat(DATE_LOCALE, { month: 'long', year: 'numeric', timeZone: 'UTC' });
const DAY_FORMAT = new Intl.DateTimeFormat(DATE_LOCALE, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric', timeZone: 'UTC' });
const SHORT_FORMAT = new Intl.DateTimeFormat(DATE_LOCALE, { day: 'numeric', month: 'short', timeZone: 'UTC' });

/** Formats a local date ("YYYY-MM-DD") without any zone shift. */
export function formatDate(date: string, format: Intl.DateTimeFormat): string {
  const w = parseLocal(date);
  return format.format(new Date(Date.UTC(w.year, w.month - 1, w.day, 12)));
}

/** Calendar view state: which view, around which date, in which zone. */
@Injectable({ providedIn: 'root' })
export class CalendarView {
  private readonly store = inject(CalendarStore);
  private readonly now = inject(CLOCK);

  readonly displayTz = signal(inject(DISPLAY_TIME_ZONE));
  readonly view = signal<CalendarViewKind>('week');
  readonly anchor = signal(localDateOf(this.now(), this.displayTz()));
  readonly editor = signal<EditorRequest | null>(null);
  readonly focusedKey = signal<string | null>(null);

  readonly today = computed(() => localDateOf(this.now(), this.displayTz()));

  /** First and exclusive last local date of the visible range. */
  readonly range = computed<{ start: string; end: string }>(() => {
    const anchor = this.anchor();
    const monday = addDaysToDate(anchor, -weekdayIndex(parseLocal(anchor)));
    switch (this.view()) {
      case 'day':
        return { start: anchor, end: addDaysToDate(anchor, 1) };
      case 'workweek':
        return { start: monday, end: addDaysToDate(monday, 5) };
      case 'week':
        return { start: monday, end: addDaysToDate(monday, 7) };
      case 'agenda':
        return { start: anchor, end: addDaysToDate(anchor, AGENDA_DAYS) };
      case 'month': {
        const first = anchor.slice(0, 8) + '01';
        const gridStart = addDaysToDate(first, -weekdayIndex(parseLocal(first)));
        return { start: gridStart, end: addDaysToDate(gridStart, 42) };
      }
    }
  });

  readonly days = computed(() => {
    const { start, end } = this.range();
    const days: string[] = [];
    for (let d = start; d < end; d = addDaysToDate(d, 1)) days.push(d);
    return days;
  });

  readonly occurrences = computed<Occurrence[]>(() => {
    const { start, end } = this.range();
    const tz = this.displayTz();
    return visibleOccurrences(this.store.events(), this.store.calendars(), startOfLocalDay(start, tz), startOfLocalDay(end, tz), tz);
  });

  readonly title = computed(() => {
    const { start, end } = this.range();
    switch (this.view()) {
      case 'day':
        return formatDate(start, DAY_FORMAT);
      case 'month':
        return formatDate(this.anchor(), MONTH_FORMAT);
      default:
        return `${formatDate(start, SHORT_FORMAT)} – ${formatDate(addDaysToDate(end, -1), SHORT_FORMAT)} ${parseLocal(start).year}`;
    }
  });

  setView(view: CalendarViewKind): void {
    this.view.set(view);
  }

  goToday(): void {
    this.anchor.set(this.today());
  }

  goTo(date: string): void {
    this.anchor.set(date);
  }

  /** Previous/next page of the current view. */
  page(direction: 1 | -1): void {
    const anchor = this.anchor();
    switch (this.view()) {
      case 'day':
        this.anchor.set(addDaysToDate(anchor, direction));
        break;
      case 'workweek':
      case 'week':
        this.anchor.set(addDaysToDate(anchor, 7 * direction));
        break;
      case 'agenda':
        this.anchor.set(addDaysToDate(anchor, AGENDA_DAYS * direction));
        break;
      case 'month': {
        const w = parseLocal(anchor);
        const index = w.month - 1 + direction;
        const year = w.year + Math.floor(index / 12);
        const month = ((index % 12) + 12) % 12 + 1;
        this.anchor.set(`${String(year).padStart(4, '0')}-${String(month).padStart(2, '0')}-01`);
        break;
      }
    }
  }

  /** Opens the editor for a new event at a local day/time (display zone). */
  createAt(date: string, minutes = 9 * 60, allDay = false): void {
    const pad = (n: number) => String(n).padStart(2, '0');
    const start = `${date}T${pad(Math.floor(minutes / 60))}:${pad(minutes % 60)}`;
    const endMinutes = Math.min(minutes + 60, 23 * 60 + 59);
    const end = allDay ? `${addDaysToDate(date, 1)}T00:00` : `${date}T${pad(Math.floor(endMinutes / 60))}:${pad(endMinutes % 60)}`;
    this.editor.set({ mode: 'create', start: allDay ? `${date}T00:00` : start, end, allDay });
  }

  /** Minutes since local midnight (display zone) of an instant. */
  minutesOf(instant: Date): number {
    const w = wallTimeOf(instant, this.displayTz());
    return w.hour * 60 + w.minute;
  }

  dateOf(instant: Date): string {
    return localDateOf(instant, this.displayTz());
  }
}

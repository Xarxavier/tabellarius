import { computed, effect, inject, Injectable, signal, untracked } from '@angular/core';

import { I18n, MessageKey } from '../i18n';
import { CLOCK } from '../mail/mail-store';
import { CalendarStore, DISPLAY_TIME_ZONE, visibleOccurrences } from './calendar-store';
import { capitalize } from './format';
import { Occurrence } from './models';
import { addDaysToDate, localDateOf, parseLocal, startOfLocalDay, weekdayIndex, wallTimeOf } from './tz';

export type CalendarViewKind = 'day' | 'workweek' | 'week' | 'month' | 'agenda';

/** The views, in the order the view switch shows them. */
export const CALENDAR_VIEWS: readonly CalendarViewKind[] = ['day', 'workweek', 'week', 'month', 'agenda'];

/** Message key of each view's name ("Day", "Work week"…): `i18n.t(CALENDAR_VIEW_LABELS[view])`. */
export const CALENDAR_VIEW_LABELS: Readonly<Record<CalendarViewKind, MessageKey>> = {
  day: 'cal.view.day',
  workweek: 'cal.view.workweek',
  week: 'cal.view.week',
  month: 'cal.view.month',
  agenda: 'cal.view.agenda',
};

/** Days shown by the agenda view. */
export const AGENDA_DAYS = 30;

/** What the event sheet opens with. */
export type EditorRequest =
  | { readonly mode: 'create'; readonly start: string; readonly end: string; readonly allDay: boolean }
  | { readonly mode: 'edit'; readonly occurrence: Occurrence };

/** Date formats of the calendar headings (local dates, so always formatted in UTC). */
export const MONTH_FORMAT: Intl.DateTimeFormatOptions = { month: 'long', year: 'numeric', timeZone: 'UTC' };
const DAY_FORMAT: Intl.DateTimeFormatOptions = { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric', timeZone: 'UTC' };
const SHORT_FORMAT: Intl.DateTimeFormatOptions = { day: 'numeric', month: 'short', timeZone: 'UTC' };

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
  private readonly i18n = inject(I18n);

  readonly displayTz = signal(inject(DISPLAY_TIME_ZONE));
  readonly view = signal<CalendarViewKind>('week');
  readonly anchor = signal(localDateOf(this.now(), this.displayTz()));
  readonly editor = signal<EditorRequest | null>(null);
  readonly focusedKey = signal<string | null>(null);
  /**
   * Whether anything has shown calendar data yet (the calendar module, an invitation, the event
   * sheet, the command palette's event search). Until then nothing is loaded, so starting the app
   * makes no calendar requests (see `activate`).
   */
  private readonly active = signal(false);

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
    const format = (options: Intl.DateTimeFormatOptions) => this.i18n.dateFormat(options);
    switch (this.view()) {
      case 'day':
        return capitalize(formatDate(start, format(DAY_FORMAT)));
      case 'month':
        return capitalize(formatDate(this.anchor(), format(MONTH_FORMAT)));
      default: {
        const short = format(SHORT_FORMAT);
        return `${formatDate(start, short)} – ${formatDate(addDaysToDate(end, -1), short)} ${parseLocal(start).year}`;
      }
    }
  });

  constructor() {
    // Stores that load events by window fetch the visible range when it is not loaded yet.
    effect(() => {
      if (!this.active()) return;
      const { start, end } = this.range();
      const tz = this.displayTz();
      untracked(() => this.store.ensureRange(startOfLocalDay(start, tz), startOfLocalDay(end, tz)));
    });
  }

  /** Something is about to show calendar data: loads the visible range from now on. */
  activate(): void {
    // Called from component constructors, possibly while a parent template renders.
    untracked(() => this.active.set(true));
  }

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

import {
  afterNextRender,
  ChangeDetectionStrategy,
  Component,
  computed,
  DestroyRef,
  ElementRef,
  inject,
  Injector,
  signal,
  viewChild,
} from '@angular/core';

import { I18n, TPipe } from '../i18n';
import { CLOCK } from '../mail/mail-store';
import { CalendarActions } from './calendar-actions';
import { canEdit, CalendarStore } from './calendar-store';
import { CalendarView } from './calendar-view';
import { layoutDay, Placed } from './layout';
import { Occurrence } from './models';
import { formatClockMinutes, occurrenceLabel } from './format';

/** Pixels per hour in the time grid. */
export const HOUR_PX = 48;
const SNAP = 15;

interface DragState {
  readonly key: string;
  readonly mode: 'move' | 'resize';
  readonly startX: number;
  readonly startY: number;
  readonly columnWidth: number;
  readonly dayIndex: number;
  readonly minutes: number;
  readonly days: number;
  readonly moved: boolean;
}

/** Day / work week / week views: all-day lane + 24 h grid with drag to move/resize. */
@Component({
  selector: 'tab-time-grid',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [TPipe],
  templateUrl: './time-grid.html',
  styleUrl: './time-grid.css',
})
export class TimeGrid {
  protected readonly view = inject(CalendarView);
  private readonly store = inject(CalendarStore);
  private readonly actions = inject(CalendarActions);
  private readonly host = inject(ElementRef<HTMLElement>);
  private readonly injector = inject(Injector);
  private readonly clock = inject(CLOCK);
  private readonly i18n = inject(I18n);
  private readonly scroller = viewChild.required<ElementRef<HTMLElement>>('scroll');

  protected readonly hourPx = HOUR_PX;
  protected readonly hours = Array.from({ length: 24 }, (_, h) => h);
  protected readonly drag = signal<DragState | null>(null);
  private readonly tick = signal(0);
  private suppressClick = false;

  protected readonly columns = computed(() => `56px repeat(${this.view.days().length}, minmax(0, 1fr))`);
  private readonly colors = computed(() => new Map(this.store.calendars().map((c) => [c.id, c.color])));

  /** Timed occurrences laid out per day (an event spanning midnight appears in both days). */
  protected readonly placed = computed(() => {
    const byDay = new Map<string, Placed[]>();
    const days = this.view.days();
    const timed = this.view.occurrences().filter((o) => !o.allDay);
    for (const day of days) {
      const items = timed
        .filter((o) => this.view.dateOf(o.start) <= day && this.view.dateOf(new Date(o.end.getTime() - 1)) >= day)
        .map((occurrence) => ({
          occurrence,
          top: this.view.dateOf(occurrence.start) === day ? this.view.minutesOf(occurrence.start) : 0,
          bottom: this.view.dateOf(occurrence.end) === day ? this.view.minutesOf(occurrence.end) : 1440,
        }));
      byDay.set(day, layoutDay(items));
    }
    return byDay;
  });

  protected readonly allDay = computed(() => {
    const byDay = new Map<string, Occurrence[]>();
    const occ = this.view.occurrences().filter((o) => o.allDay);
    for (const day of this.view.days()) {
      byDay.set(day, occ.filter((o) => o.startDate! <= day && o.endDate! > day));
    }
    return byDay;
  });

  protected readonly nowMinutes = computed(() => {
    this.tick();
    return this.view.minutesOf(this.clock());
  });

  constructor() {
    const timer = setInterval(() => this.tick.update((t) => t + 1), 60_000);
    inject(DestroyRef).onDestroy(() => clearInterval(timer));
    afterNextRender(() => {
      this.scroller().nativeElement.scrollTop = 7.5 * HOUR_PX;
    });
  }

  protected color(o: Occurrence): string {
    return this.colors().get(o.event.calendarId) ?? 'var(--hud-accent-1)';
  }

  protected label(o: Occurrence): string {
    return occurrenceLabel(o, this.view.displayTz(), this.i18n);
  }

  protected time(o: Occurrence): string {
    return `${formatClockMinutes(this.view.minutesOf(o.start))} – ${formatClockMinutes(this.view.minutesOf(o.end))}`;
  }

  protected hourLabel(h: number): string {
    return formatClockMinutes(h * 60);
  }

  protected weekday(day: string): string {
    return this.i18n.dateFormat({ weekday: 'short', timeZone: 'UTC' }).format(new Date(day + 'T12:00:00Z'));
  }

  /** Accessible name of a day header: "Open Wednesday 18 November". */
  protected openDayLabel(day: string): string {
    const date = this.i18n.dateFormat({ weekday: 'long', day: 'numeric', month: 'long', timeZone: 'UTC' }).format(new Date(day + 'T12:00:00Z'));
    return this.i18n.t('cal.openDay', { date });
  }

  protected dayNumber(day: string): number {
    return Number(day.slice(8, 10));
  }

  protected openDay(day: string): void {
    this.view.goTo(day);
    this.view.setView('day');
  }

  // ---------- Positioning (with live drag preview) ----------

  protected top(p: Placed): number {
    const d = this.drag();
    const shift = d && d.key === p.occurrence.key && d.mode === 'move' ? d.minutes : 0;
    return ((p.top + shift) / 60) * HOUR_PX;
  }

  protected height(p: Placed): number {
    const d = this.drag();
    const grow = d && d.key === p.occurrence.key && d.mode === 'resize' ? d.minutes : 0;
    return Math.max(((p.bottom - p.top + grow) / 60) * HOUR_PX, 12);
  }

  protected translate(p: Placed): string | null {
    const d = this.drag();
    return d && d.key === p.occurrence.key && d.mode === 'move' && d.days ? `translateX(${d.days * d.columnWidth}px)` : null;
  }

  // ---------- Mouse / pen / touch ----------

  protected startDrag(event: PointerEvent, p: Placed, mode: 'move' | 'resize', dayIndex: number): void {
    if (event.button !== 0) return;
    event.stopPropagation();
    if (!canEdit(p.occurrence.event)) return; // invitations open on click but never move
    const body = (this.host.nativeElement as HTMLElement).querySelector('.tg-body') as HTMLElement;
    const columnWidth = (body.getBoundingClientRect().width - 56) / this.view.days().length;
    (event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId);
    this.drag.set({
      key: p.occurrence.key,
      mode,
      startX: event.clientX,
      startY: event.clientY,
      columnWidth,
      dayIndex,
      minutes: 0,
      days: 0,
      moved: false,
    });
  }

  protected onPointerMove(event: PointerEvent): void {
    const d = this.drag();
    if (!d) return;
    const minutes = Math.round(((event.clientY - d.startY) / HOUR_PX) * 60 / SNAP) * SNAP;
    const maxDays = this.view.days().length - 1;
    const days =
      d.mode === 'move'
        ? Math.min(maxDays - d.dayIndex, Math.max(-d.dayIndex, Math.round((event.clientX - d.startX) / d.columnWidth)))
        : 0;
    const moved = d.moved || Math.abs(event.clientY - d.startY) > 4 || Math.abs(event.clientX - d.startX) > 4;
    this.drag.set({ ...d, minutes, days, moved });
  }

  protected onPointerUp(p: Placed): void {
    const d = this.drag();
    this.drag.set(null);
    if (!d || d.key !== p.occurrence.key) return;
    if (!d.moved) return; // a plain click opens the event (click handler)
    this.suppressClick = true;
    const startDelta = d.mode === 'move' ? d.days * 1440 + d.minutes : 0;
    const endDelta = d.mode === 'move' ? startDelta : d.minutes;
    this.actions.shift(p.occurrence, startDelta, endDelta);
    this.refocus(p.occurrence);
  }

  protected open(o: Occurrence): void {
    if (this.suppressClick) {
      this.suppressClick = false;
      return;
    }
    this.view.editor.set({ mode: 'edit', occurrence: o });
  }

  /** Double-click on an empty slot creates an event there. */
  protected createAt(event: MouseEvent, day: string): void {
    if ((event.target as HTMLElement).closest('.ev')) return;
    const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const minutes = Math.floor(((event.clientY - rect.top) / HOUR_PX) * 2) * 30;
    this.view.createAt(day, Math.max(0, Math.min(minutes, 23 * 60)));
  }

  // ---------- Keyboard alternatives ----------

  protected onEventKey(event: KeyboardEvent, o: Occurrence): void {
    if (event.key === 'Delete') {
      event.preventDefault();
      this.actions.delete(o);
      return;
    }
    if (!event.altKey) return;
    const step = { ArrowUp: -SNAP, ArrowDown: SNAP, ArrowLeft: -1440, ArrowRight: 1440 }[event.key];
    if (step === undefined) return;
    event.preventDefault();
    if (event.shiftKey) {
      if (Math.abs(step) === SNAP) this.actions.shift(o, 0, step);
    } else {
      this.actions.shift(o, step, step);
    }
    this.refocus(o);
  }

  /** Focus follows the event after a move (a single event's key changes with its start). */
  private refocus(o: Occurrence): void {
    const selector = o.event.rrule ? `[data-key="${CSS.escape(o.key)}"]` : `[data-uid="${CSS.escape(o.uid)}"]`;
    afterNextRender(
      () => {
        const el = (this.host.nativeElement as HTMLElement).querySelector<HTMLElement>(selector);
        el?.focus();
      },
      { injector: this.injector },
    );
  }
}

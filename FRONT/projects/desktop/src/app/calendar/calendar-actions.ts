import { inject, Injectable } from '@angular/core';
import { ToastService } from '@tab/ui';

import { I18n } from '../i18n';
import { canEdit, CalendarStore } from './calendar-store';
import { CalendarView } from './calendar-view';
import { Occurrence } from './models';
import { addMinutesLocal, formatLocal, instantOf, wallTimeOf } from './tz';

/** Calendar edits with toasts and undo: drag/keyboard moves, resizes, deletes. */
@Injectable({ providedIn: 'root' })
export class CalendarActions {
  private readonly store = inject(CalendarStore);
  private readonly view = inject(CalendarView);
  private readonly toasts = inject(ToastService);
  private readonly i18n = inject(I18n);

  /**
   * Moves an occurrence by `startDelta` minutes and changes its end by `endDelta` minutes,
   * measured on the display zone's wall clock, then stored in the event's own zone.
   */
  shift(occurrence: Occurrence, startDelta: number, endDelta: number): void {
    if (!startDelta && !endDelta) return;
    const event = occurrence.event;
    if (!canEdit(event)) {
      this.toasts.show(this.i18n.t('cal.toast.organizerOnly'));
      return;
    }
    let start: string;
    let end: string;
    if (event.allDay) {
      const days = Math.round(startDelta / 1440);
      const endDays = Math.round(endDelta / 1440);
      if (!days && !endDays) return;
      start = formatLocal(addMinutesLocal(wallTimeOf(occurrence.start, this.view.displayTz()), days * 1440));
      end = formatLocal(addMinutesLocal(wallTimeOf(occurrence.end, this.view.displayTz()), endDays * 1440));
    } else {
      const display = this.view.displayTz();
      const tz = event.tzid ?? display;
      const move = (instant: Date, delta: number) =>
        formatLocal(wallTimeOf(instantOf(addMinutesLocal(wallTimeOf(instant, display), delta), display), tz));
      start = move(occurrence.start, startDelta);
      end = move(occurrence.end, endDelta);
    }
    if (end <= start) {
      this.toasts.show(this.i18n.t('cal.toast.endAfterStart'));
      return;
    }
    const undo = this.store.move(event.uid, occurrence.recurrenceId, start, end, 'occurrence');
    const moved = startDelta === endDelta;
    const message = event.rrule
      ? moved
        ? 'cal.toast.occurrenceMoved'
        : 'cal.toast.occurrenceResized'
      : moved
        ? 'cal.toast.eventMoved'
        : 'cal.toast.eventResized';
    this.toasts.show(this.i18n.t(message), undo);
  }

  delete(occurrence: Occurrence): void {
    const recurring = !!occurrence.event.rrule;
    const undo = recurring
      ? this.store.deleteOccurrence(occurrence.uid, occurrence.recurrenceId)
      : this.store.delete(occurrence.uid);
    this.toasts.show(this.i18n.t(recurring ? 'cal.toast.occurrenceDeleted' : 'cal.toast.eventDeleted'), undo);
  }

  deleteSeries(occurrence: Occurrence): void {
    this.toasts.show(this.i18n.t('cal.toast.seriesDeleted'), this.store.delete(occurrence.uid));
  }
}

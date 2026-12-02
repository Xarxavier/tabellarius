import { ChangeDetectionStrategy, Component, computed, inject } from '@angular/core';

import { I18n, TPipe } from '../i18n';
import { CalendarStore } from './calendar-store';
import { CalendarView } from './calendar-view';
import { formatClockMinutes, occurrenceLabel } from './format';
import { Occurrence } from './models';

const SHOWN_PER_DAY = 3;

/** Month view: 6 × 7 grid, up to three events per day plus a "+n more" link to the day. */
@Component({
  selector: 'tab-month-grid',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [TPipe],
  template: `
    <div class="mg-head" aria-hidden="true">
      @for (w of weekdays(); track $index) {
        <span>{{ w }}</span>
      }
    </div>
    <div class="mg" role="grid" [attr.aria-label]="view.title()">
      @for (week of weeks(); track week[0]) {
        <div class="mg-row" role="row">
          @for (day of week; track day) {
            @let items = byDay().get(day) ?? [];
            <div
              class="cell"
              role="gridcell"
              [class.other]="day.slice(0, 7) !== view.anchor().slice(0, 7)"
              [class.today]="day === view.today()"
              (dblclick)="view.createAt(day)"
            >
              <button class="dn" type="button" [attr.aria-label]="openDayLabel(day)" (click)="openDay(day)">{{ +day.slice(8) }}</button>
              @for (o of items.slice(0, shown); track o.key) {
                <button class="chip-ev" type="button" [style.--c]="color(o)" [class.all]="o.allDay" [attr.aria-label]="label(o)" (click)="open(o)">
                  @if (!o.allDay) {
                    <span class="t mono">{{ time(o) }}</span>
                  }{{ o.event.title }}
                </button>
              }
              @if (items.length > shown) {
                <button class="more" type="button" (click)="openDay(day)">{{ 'cal.more' | t: { n: items.length - shown } }}</button>
              }
            </div>
          }
        </div>
      }
    </div>
  `,
  styles: `
    :host {
      flex: 1;
      min-height: 0;
      display: flex;
      flex-direction: column;
      padding: 0 12px 12px;
    }
    .mg-head {
      display: grid;
      grid-template-columns: repeat(7, minmax(0, 1fr));
      font-family: var(--hud-font-mono);
      font-size: 10.5px;
      letter-spacing: 0.14em;
      text-transform: uppercase;
      color: var(--hud-text-3);
      padding-bottom: 4px;
      text-align: center;
    }
    .mg {
      flex: 1;
      display: grid;
      grid-template-rows: repeat(6, minmax(0, 1fr));
      gap: 4px;
    }
    .mg-row {
      display: grid;
      grid-template-columns: repeat(7, minmax(0, 1fr));
      gap: 4px;
    }
    .cell {
      container-type: inline-size;
      min-width: 0;
      min-height: 0;
      overflow: hidden;
      display: flex;
      flex-direction: column;
      gap: 2px;
      padding: 4px;
      border-radius: 10px;
      background: rgba(150, 180, 255, 0.03);
      border: 1px solid rgba(150, 180, 255, 0.07);
    }
    /*
     * The design fades other-month cells with opacity .45, which drops their text below 4.5:1.
     * Same intent with colour: quieter surface and muted text that still passes contrast.
     */
    .cell.other {
      background: rgba(150, 180, 255, 0.015);
      border-color: rgba(150, 180, 255, 0.04);
    }
    .cell.other .dn,
    .cell.other .t {
      color: var(--hud-text-3);
    }
    .cell.other .chip-ev {
      color: var(--hud-text-2);
      background: color-mix(in srgb, var(--c) 7%, transparent);
      border-left-color: color-mix(in srgb, var(--c) 55%, transparent);
    }
    .cell.today {
      border-color: color-mix(in srgb, var(--hud-accent-1) 55%, transparent);
      box-shadow: inset 0 0 calc(var(--hud-glow) * 18px) color-mix(in srgb, var(--hud-accent-1) 12%, transparent);
    }
    .dn {
      align-self: flex-start;
      border: 0;
      background: transparent;
      color: var(--hud-text-2);
      font-family: var(--hud-font-ui);
      font-weight: 700;
      font-size: 13px;
      cursor: pointer;
      padding: 0 4px;
      border-radius: 6px;
    }
    .cell.today .dn {
      color: var(--hud-accent-1);
    }
    .chip-ev {
      display: block;
      width: 100%;
      text-align: left;
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
      font-size: 12px;
      padding: 1px 6px;
      border-radius: 6px;
      border: 0;
      border-left: 3px solid var(--c);
      background: color-mix(in srgb, var(--c) 14%, transparent);
      color: var(--hud-text);
      cursor: pointer;
    }
    .t {
      font-size: 10.5px;
      color: var(--hud-text-2);
      margin-right: 4px;
    }
    /* Narrow day cells: the title is what identifies the event, so the time gives way. */
    @container (max-width: 100px) {
      .t {
        display: none;
      }
    }
    .more {
      align-self: flex-start;
      border: 0;
      background: transparent;
      color: var(--hud-accent-1);
      font-size: 11.5px;
      cursor: pointer;
      padding: 0 6px;
    }
  `,
})
export class MonthGrid {
  protected readonly view = inject(CalendarView);
  private readonly store = inject(CalendarStore);
  private readonly i18n = inject(I18n);
  /** Short weekday names from Monday ("Mon", "lun"). 2024-01-01 was a Monday. */
  protected readonly weekdays = computed(() => {
    const format = this.i18n.dateFormat({ weekday: 'short', timeZone: 'UTC' });
    return Array.from({ length: 7 }, (_, i) => format.format(new Date(Date.UTC(2024, 0, 1 + i, 12))));
  });
  protected readonly shown = SHOWN_PER_DAY;

  protected readonly weeks = computed(() => {
    const days = this.view.days();
    return Array.from({ length: days.length / 7 }, (_, i) => days.slice(i * 7, i * 7 + 7));
  });

  protected readonly byDay = computed(() => {
    const map = new Map<string, Occurrence[]>();
    for (const day of this.view.days()) map.set(day, []);
    for (const o of this.view.occurrences()) {
      if (o.allDay) {
        for (const day of this.view.days()) if (o.startDate! <= day && o.endDate! > day) map.get(day)!.push(o);
      } else {
        map.get(this.view.dateOf(o.start))?.push(o);
      }
    }
    for (const list of map.values()) list.sort((a, b) => Number(b.allDay) - Number(a.allDay) || a.start.getTime() - b.start.getTime());
    return map;
  });

  private readonly colors = computed(() => new Map(this.store.calendars().map((c) => [c.id, c.color])));

  protected color(o: Occurrence): string {
    return this.colors().get(o.event.calendarId) ?? 'var(--hud-accent-1)';
  }

  protected time(o: Occurrence): string {
    return formatClockMinutes(this.view.minutesOf(o.start));
  }

  protected label(o: Occurrence): string {
    return occurrenceLabel(o, this.view.displayTz(), this.i18n);
  }

  protected openDayLabel(day: string): string {
    const date = this.i18n.dateFormat({ weekday: 'long', day: 'numeric', month: 'long', timeZone: 'UTC' }).format(new Date(day + 'T12:00:00Z'));
    return this.i18n.t('cal.openDay', { date });
  }

  protected openDay(day: string): void {
    this.view.goTo(day);
    this.view.setView('day');
  }

  protected open(o: Occurrence): void {
    this.view.editor.set({ mode: 'edit', occurrence: o });
  }
}

import { ChangeDetectionStrategy, Component, computed, inject, signal } from '@angular/core';
import { Icon } from '@tab/ui';

import { I18n, TPipe } from '../i18n';
import { CalendarView, formatDate, MONTH_FORMAT } from './calendar-view';
import { capitalize } from './format';
import { addDaysToDate, parseLocal, weekdayIndex } from './tz';

/** Small month navigator: picks the date the main view shows. Arrow keys move by day/week. */
@Component({
  selector: 'tab-mini-month',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, TPipe],
  template: `
    <div class="mm-head">
      <span class="mm-title">{{ title() }}</span>
      <button class="icon-btn" type="button" [attr.aria-label]="'cal.previousMonth' | t" (click)="shift(-1)"><tab-icon name="chevLeft" size="ico-sm" /></button>
      <button class="icon-btn" type="button" [attr.aria-label]="'cal.nextMonth' | t" (click)="shift(1)"><tab-icon name="chevRight" size="ico-sm" /></button>
    </div>
    <div class="mm-grid" role="grid" [attr.aria-label]="title()" (keydown)="onKey($event)">
      @for (w of weekdays(); track $index) {
        <span class="wd" aria-hidden="true">{{ w }}</span>
      }
      @for (day of days(); track day) {
        <button
          class="d"
          type="button"
          role="gridcell"
          [class.other]="day.slice(0, 7) !== month()"
          [class.today]="day === view.today()"
          [class.sel]="day === view.anchor()"
          [class.inrange]="inRange(day)"
          [attr.tabindex]="day === view.anchor() ? 0 : -1"
          [attr.aria-selected]="day === view.anchor()"
          [attr.data-day]="day"
          (click)="pick(day)"
        >
          {{ +day.slice(8) }}
        </button>
      }
    </div>
  `,
  styles: `
    :host {
      display: block;
    }
    .mm-head {
      display: flex;
      align-items: center;
      gap: 2px;
    }
    .mm-title {
      flex: 1;
      font-family: var(--hud-font-ui);
      font-weight: 600;
      font-size: 14px;
    }
    .mm-grid {
      display: grid;
      grid-template-columns: repeat(7, 1fr);
      gap: 2px;
      text-align: center;
    }
    .wd {
      font-family: var(--hud-font-mono);
      font-size: 10px;
      color: var(--hud-text-3);
      padding-bottom: 4px;
    }
    .d {
      height: 28px;
      border: 0;
      border-radius: 8px;
      background: transparent;
      color: var(--hud-text-2);
      font-size: 12.5px;
      cursor: pointer;
    }
    .d:hover {
      background: var(--hud-tint-hover);
      color: var(--hud-text);
    }
    /* Dimmed with the muted text colour rather than opacity: keeps 4.5:1 contrast. */
    .d.other {
      color: var(--hud-text-3);
    }
    .d.inrange {
      background: color-mix(in srgb, var(--hud-accent-1) 9%, transparent);
    }
    .d.today {
      color: var(--hud-accent-1);
      font-weight: 700;
    }
    .d.sel {
      color: var(--hud-on-accent);
      background: linear-gradient(135deg, var(--hud-accent-1), var(--hud-accent-2));
    }
  `,
})
export class MiniMonth {
  protected readonly view = inject(CalendarView);
  private readonly i18n = inject(I18n);
  /** Narrow weekday names from Monday ("M T W…", "L M X…"). 2024-01-01 was a Monday. */
  protected readonly weekdays = computed(() => {
    const format = this.i18n.dateFormat({ weekday: 'narrow', timeZone: 'UTC' });
    return Array.from({ length: 7 }, (_, i) => format.format(new Date(Date.UTC(2024, 0, 1 + i, 12))));
  });
  private readonly offset = signal(0);

  protected readonly month = computed(() => {
    const w = parseLocal(this.view.anchor());
    const index = w.month - 1 + this.offset();
    const year = w.year + Math.floor(index / 12);
    const month = (((index % 12) + 12) % 12) + 1;
    return `${String(year).padStart(4, '0')}-${String(month).padStart(2, '0')}`;
  });

  protected readonly title = computed(() => capitalize(formatDate(this.month() + '-01', this.i18n.dateFormat(MONTH_FORMAT))));

  protected readonly days = computed(() => {
    const first = this.month() + '-01';
    const start = addDaysToDate(first, -weekdayIndex(parseLocal(first)));
    return Array.from({ length: 42 }, (_, i) => addDaysToDate(start, i));
  });

  protected inRange(day: string): boolean {
    const { start, end } = this.view.range();
    return this.view.view() !== 'month' && day >= start && day < end;
  }

  protected shift(direction: number): void {
    this.offset.update((o) => o + direction);
  }

  protected pick(day: string): void {
    this.offset.set(0);
    this.view.goTo(day);
  }

  protected onKey(event: KeyboardEvent): void {
    const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7 }[event.key];
    if (step === undefined) return;
    event.preventDefault();
    const grid = event.currentTarget as HTMLElement;
    this.pick(addDaysToDate(this.view.anchor(), step));
    setTimeout(() => grid.querySelector<HTMLElement>(`[data-day="${this.view.anchor()}"]`)?.focus());
  }
}

import { ChangeDetectionStrategy, Component, computed, inject } from '@angular/core';
import { EmptyState, Icon } from '@tab/ui';

import { I18n, TPipe } from '../i18n';
import { CalendarStore } from './calendar-store';
import { AGENDA_DAYS, CalendarView, formatDate } from './calendar-view';
import { formatClockMinutes } from './format';
import { Occurrence } from './models';
import { describeRule } from './recurrence';

const DAY_FORMAT: Intl.DateTimeFormatOptions = { weekday: 'long', day: 'numeric', month: 'long', timeZone: 'UTC' };

/** Agenda: the next 30 days as a list grouped by day. */
@Component({
  selector: 'tab-agenda-list',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [EmptyState, Icon, TPipe],
  template: `
    @for (group of groups(); track group.day) {
      <section class="ag-day" [attr.aria-label]="group.label">
        <h3 class="grp" [class.today]="group.day === view.today()">{{ group.label }}</h3>
        <ul>
          @for (o of group.items; track o.key) {
            <li>
              <button class="ag-ev" type="button" [style.--c]="color(o)" (click)="open(o)">
                <span class="when mono">{{ o.allDay ? ('cal.allDayCaps' | t) : time(o) }}</span>
                <span class="what">
                  <strong>{{ o.event.title }}</strong>
                  <small>
                    {{ calendarName(o) }}
                    @if (o.event.location) {
                      · {{ o.event.location }}
                    }
                    @if (o.event.rrule) {
                      · {{ rule(o) }}
                    }
                  </small>
                </span>
                @if (o.event.rrule) {
                  <tab-icon name="repeat" size="ico-sm" />
                }
              </button>
            </li>
          }
        </ul>
      </section>
    } @empty {
      <tab-empty-state [heading]="'cal.agenda.emptyTitle' | t">{{ 'cal.agenda.empty' | t: { n: agendaDays } }}</tab-empty-state>
    }
  `,
  styles: `
    :host {
      flex: 1;
      min-height: 0;
      overflow-y: auto;
      padding: 4px 18px 24px;
      display: flex;
      flex-direction: column;
    }
    .grp {
      display: flex;
      align-items: center;
      gap: 10px;
      /* Design spacing: 10 px above, 3 px below plus the 6 px list gap. */
      padding: 10px 6px 9px;
      font-family: var(--hud-font-mono);
      font-size: 10.5px;
      font-weight: 400;
      letter-spacing: 0.16em;
      text-transform: uppercase;
      color: var(--hud-text-3);
    }
    .ag-day + .ag-day {
      margin-top: 6px;
    }
    .grp.today {
      color: var(--hud-accent-1);
    }
    .grp::after {
      content: '';
      flex: 1;
      height: 1px;
      background: linear-gradient(90deg, var(--hud-line-2), transparent);
    }
    ul {
      list-style: none;
      margin: 0;
      padding: 0;
      display: flex;
      flex-direction: column;
      gap: 6px;
    }
    .ag-ev {
      width: 100%;
      display: flex;
      align-items: center;
      gap: 14px;
      padding: 10px 14px;
      border-radius: 14px;
      border: 1px solid rgba(150, 180, 255, 0.07);
      border-left: 3px solid var(--c);
      background: rgba(150, 180, 255, 0.03);
      color: var(--hud-text);
      text-align: left;
      cursor: pointer;
    }
    .ag-ev:hover {
      background: var(--hud-tint);
    }
    .when {
      width: 110px;
      flex: none;
      font-size: 12px;
      color: var(--hud-text-2);
    }
    .what {
      flex: 1;
      display: flex;
      flex-direction: column;
      min-width: 0;
    }
    strong {
      font-weight: 700;
    }
    small {
      color: var(--hud-text-3);
      font-size: 12.5px;
    }
  `,
})
export class AgendaList {
  protected readonly view = inject(CalendarView);
  private readonly store = inject(CalendarStore);
  private readonly i18n = inject(I18n);
  protected readonly agendaDays = AGENDA_DAYS;

  protected readonly groups = computed(() => {
    const format = this.i18n.dateFormat(DAY_FORMAT);
    const groups: { day: string; label: string; items: Occurrence[] }[] = [];
    for (const day of this.view.days()) {
      const items = this.view
        .occurrences()
        .filter((o) => (o.allDay ? o.startDate! <= day && o.endDate! > day : this.view.dateOf(o.start) === day));
      if (items.length) groups.push({ day, label: formatDate(day, format), items });
    }
    return groups;
  });

  protected color(o: Occurrence): string {
    return this.store.calendars().find((c) => c.id === o.event.calendarId)?.color ?? 'var(--hud-accent-1)';
  }

  protected calendarName(o: Occurrence): string {
    return this.store.calendars().find((c) => c.id === o.event.calendarId)?.name ?? '';
  }

  protected time(o: Occurrence): string {
    return `${formatClockMinutes(this.view.minutesOf(o.start))} – ${formatClockMinutes(this.view.minutesOf(o.end))}`;
  }

  protected rule(o: Occurrence): string {
    return describeRule(o.event.rrule, this.i18n);
  }

  protected open(o: Occurrence): void {
    this.view.editor.set({ mode: 'edit', occurrence: o });
  }
}

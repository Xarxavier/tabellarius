import { ChangeDetectionStrategy, Component, computed, inject } from '@angular/core';
import { Icon } from '@tab/ui';

import { MailStore } from '../mail/mail-store';
import { AgendaList } from './agenda-list';
import { CalendarStore } from './calendar-store';
import { CalendarView, CalendarViewKind, VIEW_LABELS } from './calendar-view';
import { MiniMonth } from './mini-month';
import { MonthGrid } from './month-grid';
import { TimeGrid } from './time-grid';
import { offsetMinutes } from './tz';

/** Calendar module: navigator rail (mini month, calendars per account) and the main view. */
@Component({
  selector: 'tab-calendar-page',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [AgendaList, Icon, MiniMonth, MonthGrid, TimeGrid],
  template: `
    <aside class="rail glass" aria-label="Calendars">
      <button class="btn btn-primary new" type="button" (click)="newEvent()"><tab-icon name="plus" />New event</button>
      <tab-mini-month />
      <div class="cals">
        @for (group of groups(); track group.account.id) {
          <fieldset>
            <legend>
              <span class="dot-orb" [style.--c]="group.account.color" aria-hidden="true">{{ group.account.label.charAt(0) }}</span>
              {{ group.account.label }}
            </legend>
            @for (calendar of group.calendars; track calendar.id) {
              <label class="cal" [style.--c]="calendar.color">
                <input type="checkbox" [checked]="calendar.visible" (change)="toggle(calendar.id, $event)" />
                <span class="swatch" aria-hidden="true"></span>
                {{ calendar.name }}
              </label>
            }
          </fieldset>
        }
      </div>
    </aside>

    <section class="main glass" aria-labelledby="cal-title">
      <header class="cal-head">
        <div class="nav">
          <button class="btn btn-ghost" type="button" (click)="view.goToday()">Today</button>
          <button class="icon-btn" type="button" aria-label="Previous" (click)="view.page(-1)"><tab-icon name="chevLeft" /></button>
          <button class="icon-btn" type="button" aria-label="Next" (click)="view.page(1)"><tab-icon name="chevRight" /></button>
          <h1 id="cal-title" aria-live="polite">{{ view.title() }}</h1>
        </div>
        <span class="tz mono" [title]="'Times shown in ' + view.displayTz()">{{ tzLabel() }}</span>
        <nav class="ftabs" aria-label="Calendar views">
          @for (kind of kinds; track kind) {
            <button class="ftab" type="button" [attr.aria-current]="view.view() === kind ? 'page' : null" (click)="view.setView(kind)">
              {{ labels[kind] }}
            </button>
          }
        </nav>
      </header>
      @switch (view.view()) {
        @case ('month') {
          <tab-month-grid />
        }
        @case ('agenda') {
          <tab-agenda-list />
        }
        @default {
          <tab-time-grid />
        }
      }
    </section>
  `,
  styleUrl: './calendar-page.css',
})
export class CalendarPage {
  protected readonly view = inject(CalendarView);
  private readonly store = inject(CalendarStore);
  private readonly mail = inject(MailStore);
  protected readonly kinds: CalendarViewKind[] = ['day', 'workweek', 'week', 'month', 'agenda'];
  protected readonly labels = VIEW_LABELS;

  protected readonly groups = computed(() =>
    this.mail.accounts().map((account) => ({
      account,
      calendars: this.store.calendars().filter((c) => c.accountId === account.id),
    })),
  );

  protected readonly tzLabel = computed(() => {
    const tz = this.view.displayTz();
    const offset = offsetMinutes(new Date(), tz);
    const sign = offset < 0 ? '−' : '+';
    const abs = Math.abs(offset);
    return `${tz.replace(/_/g, ' ')} · UTC${sign}${Math.floor(abs / 60)}${abs % 60 ? ':' + String(abs % 60).padStart(2, '0') : ''}`;
  });

  protected toggle(calendarId: string, event: Event): void {
    this.store.setVisible(calendarId, (event.target as HTMLInputElement).checked);
  }

  protected newEvent(): void {
    this.view.createAt(this.view.anchor());
  }
}

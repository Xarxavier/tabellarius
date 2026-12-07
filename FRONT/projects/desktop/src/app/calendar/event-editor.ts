import {
  afterNextRender,
  ChangeDetectionStrategy,
  Component,
  computed,
  ElementRef,
  inject,
  input,
  OnInit,
  signal,
  viewChild,
} from '@angular/core';
import { Icon, ToastService } from '@tab/ui';

import { I18n, MessageKey, MessageParams, TPipe } from '../i18n';
import { MailStore } from '../mail/mail-store';
import { CalendarActions } from './calendar-actions';
import { canEdit, CalendarStore, findConflicts } from './calendar-store';
import { CalendarView, EditorRequest } from './calendar-view';
import { formatRange } from './format';
import { REPLY_LABELS } from './invite-card';
import { Attendee, EventDraft, Frequency, RecurrenceRule } from './models';
import { addDaysToDate, instantOf, isValidTimeZone, parseLocal } from './tz';

export type RepeatChoice = 'none' | 'DAILY' | 'WEEKDAYS' | 'WEEKLY' | 'MONTHLY' | 'YEARLY';
export type EndChoice = 'never' | 'count' | 'until';

const COMMON_ZONES = [
  'UTC',
  'Europe/London',
  'Europe/Madrid',
  'Europe/Berlin',
  'America/New_York',
  'America/Chicago',
  'America/Los_Angeles',
  'America/Sao_Paulo',
  'Asia/Tokyo',
  'Asia/Singapore',
  'Australia/Sydney',
];

/** Most occurrences a numbered series can have (Outlook and Microsoft Graph's limit). */
export const MAX_OCCURRENCES = 999;

/** Reminder choices in minutes before the start (-1: none). */
export const REMINDER_CHOICES: readonly number[] = [-1, 0, 5, 15, 30, 60, 1440];

/** A validation message, kept as a key so it follows a language switch. */
interface EditorError {
  readonly key: MessageKey;
  readonly params?: MessageParams;
}

const EMAIL = /^[^\s@<>"]{1,64}@[^\s@<>"]{1,255}$/;

/** Turns the editor's repeat controls into an RRULE (null for "does not repeat"). */
export function ruleFromChoice(
  repeat: RepeatChoice,
  interval: number,
  end: EndChoice,
  count: number,
  untilDate: string,
): RecurrenceRule | null {
  if (repeat === 'none') return null;
  const freq: Frequency = repeat === 'WEEKDAYS' ? 'WEEKLY' : repeat;
  return {
    freq,
    interval: repeat === 'WEEKDAYS' ? 1 : Math.max(1, Math.min(999, Math.floor(interval) || 1)),
    ...(repeat === 'WEEKDAYS' ? { byDay: ['MO', 'TU', 'WE', 'TH', 'FR'] as const } : {}),
    ...(end === 'count' ? { count: Math.max(1, Math.min(MAX_OCCURRENCES, Math.floor(count) || 1)) } : {}),
    ...(end === 'until' && untilDate ? { until: `${untilDate}T23:59:59.000Z` } : {}),
  };
}

/** Glass sheet to create or edit an event. Recurring events are edited as a series. */
@Component({
  selector: 'tab-event-editor',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, TPipe],
  host: { role: 'dialog', 'aria-labelledby': 'ev-title', '(keydown)': 'onKeydown($event)' },
  templateUrl: './event-editor.html',
  styleUrl: './event-editor.css',
})
export class EventEditor implements OnInit {
  readonly request = input.required<EditorRequest>();
  protected readonly store = inject(CalendarStore);
  private readonly mail = inject(MailStore);
  private readonly view = inject(CalendarView);
  private readonly actions = inject(CalendarActions);
  private readonly toasts = inject(ToastService);
  private readonly i18n = inject(I18n);
  private readonly titleInput = viewChild.required<ElementRef<HTMLInputElement>>('titleInput');

  protected readonly reminderChoices = REMINDER_CHOICES;
  protected readonly title = signal('');
  protected readonly allDay = signal(false);
  protected readonly startDate = signal('');
  protected readonly startTime = signal('09:00');
  protected readonly endDate = signal('');
  protected readonly endTime = signal('10:00');
  protected readonly tzid = signal('UTC');
  protected readonly repeat = signal<RepeatChoice>('none');
  protected readonly interval = signal(1);
  protected readonly ends = signal<EndChoice>('never');
  protected readonly count = signal(10);
  protected readonly untilDate = signal('');
  protected readonly location = signal('');
  protected readonly attendees = signal('');
  protected readonly reminder = signal(15);
  protected readonly calendarId = signal('');
  protected readonly notes = signal('');
  protected readonly error = signal<EditorError | null>(null);

  protected readonly editing = computed(() => {
    const r = this.request();
    return r.mode === 'edit' ? r.occurrence : null;
  });
  /** Invitations are read-only (only the organizer changes an event); they can still be removed. */
  protected readonly readOnly = computed(() => {
    const o = this.editing();
    return !!o && !canEdit(o.event);
  });
  /** One occurrence of a provider series: no repetition of its own; edits apply to it alone. */
  protected readonly inSeries = computed(() => !!this.editing()?.event.seriesUid);
  /** Only part of the attendees or notes arrived: that part cannot be changed here. */
  protected readonly attendeesPartial = computed(() => this.editing()?.event.attendeesComplete === false);
  protected readonly notesPartial = computed(() => this.editing()?.event.notesComplete === false);
  /** Edited notes of an existing event are saved as plain text (formatting and join details go). */
  protected readonly notesReplaced = computed(() => {
    const e = this.editing()?.event;
    return !!e && !this.notesPartial() && this.notes() !== e.notes;
  });
  protected readonly maxOccurrences = MAX_OCCURRENCES;
  protected readonly zones = computed(() => [...new Set([this.view.displayTz(), ...COMMON_ZONES, this.tzid()])]);
  protected readonly calendarsByAccount = computed(() =>
    this.mail.accounts().map((account) => ({
      account,
      calendars: this.store.calendars().filter((c) => c.accountId === account.id),
    })),
  );

  /** Wall-clock start/end strings for the model (all-day end is exclusive). */
  private readonly times = computed(() => {
    if (this.allDay()) {
      return { start: `${this.startDate()}T00:00`, end: `${addDaysToDate(this.endDate() || this.startDate(), 1)}T00:00` };
    }
    return { start: `${this.startDate()}T${this.startTime()}`, end: `${this.endDate()}T${this.endTime()}` };
  });

  protected readonly conflicts = computed(() => {
    if (this.allDay()) return [];
    try {
      const { start, end } = this.times();
      const tz = this.tzid();
      return findConflicts(
        this.store.events(),
        instantOf(parseLocal(start), tz),
        instantOf(parseLocal(end), tz),
        this.view.displayTz(),
        this.editing()?.uid,
      ).map((o) => `${o.event.title} (${formatRange(o, this.view.displayTz(), this.i18n)})`);
    } catch {
      return [];
    }
  });

  constructor() {
    this.view.activate();
    afterNextRender(() => this.titleInput().nativeElement.focus());
  }

  ngOnInit(): void {
    const r = this.request();
    const defaultCalendar =
      this.store.calendars().find((c) => c.isDefault && c.visible) ?? this.store.calendars()[0];
    if (r.mode === 'create') {
      this.allDay.set(r.allDay);
      this.tzid.set(this.view.displayTz());
      this.setTimes(r.start, r.end, r.allDay);
      this.calendarId.set(defaultCalendar?.id ?? '');
      return;
    }
    const e = r.occurrence.event;
    this.title.set(e.title);
    this.allDay.set(e.allDay);
    this.tzid.set(e.tzid ?? this.view.displayTz());
    this.setTimes(e.start, e.end, e.allDay);
    this.location.set(e.location);
    this.attendees.set(e.attendees.map((a) => a.email).join(', '));
    this.reminder.set(e.reminders[0] ?? -1);
    this.calendarId.set(e.calendarId);
    this.notes.set(e.notes);
    const rule = e.rrule;
    if (rule) {
      const weekdays = rule.freq === 'WEEKLY' && rule.byDay?.length === 5 && !rule.byDay.includes('SA') && !rule.byDay.includes('SU');
      this.repeat.set(weekdays ? 'WEEKDAYS' : rule.freq);
      this.interval.set(rule.interval);
      if (rule.count) {
        this.ends.set('count');
        this.count.set(rule.count);
      } else if (rule.until) {
        this.ends.set('until');
        this.untilDate.set(rule.until.slice(0, 10));
      }
    }
  }

  private setTimes(start: string, end: string, allDay: boolean): void {
    this.startDate.set(start.slice(0, 10));
    this.startTime.set(start.slice(11, 16) || '09:00');
    this.endDate.set(allDay ? addDaysToDate(end.slice(0, 10), -1) : end.slice(0, 10));
    this.endTime.set(end.slice(11, 16) || '10:00');
  }

  protected value(event: Event): string {
    return (event.target as HTMLInputElement).value;
  }

  protected checked(event: Event): boolean {
    return (event.target as HTMLInputElement).checked;
  }

  /** "15 minutes before", "1 day before"… */
  protected reminderLabel(minutes: number): string {
    if (minutes < 0) return this.i18n.t('cal.editor.reminder.none');
    if (minutes === 0) return this.i18n.t('cal.editor.reminder.atStart');
    if (minutes % 1440 === 0) return this.i18n.t('cal.editor.reminder.days', { n: minutes / 1440 });
    if (minutes % 60 === 0) return this.i18n.t('cal.editor.reminder.hours', { n: minutes / 60 });
    return this.i18n.t('cal.editor.reminder.minutes', { n: minutes });
  }

  /** "Invitation from Ana · your answer: accepted". */
  protected invitationNote(organizer: string): string {
    const response = this.editing()?.event.myResponse ?? 'NEEDS-ACTION';
    const answer = this.i18n.t(REPLY_LABELS[response]).toLocaleLowerCase(this.i18n.locale());
    return this.i18n.t('cal.editor.invitation', { name: organizer, answer });
  }

  private draft(): EventDraft | EditorError {
    const { start, end } = this.times();
    try {
      parseLocal(start);
      parseLocal(end);
    } catch {
      return { key: 'cal.editor.error.invalidTimes' };
    }
    if (end <= start) return { key: 'cal.editor.error.endBeforeStart' };
    if (!this.allDay() && !isValidTimeZone(this.tzid())) return { key: 'cal.editor.error.unknownZone' };
    const emails = this.attendees()
      .split(/[,;\s]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    const bad = emails.find((e) => !EMAIL.test(e));
    if (bad) return { key: 'cal.editor.error.badEmail', params: { email: bad } };
    if (!this.calendarId()) return { key: 'cal.editor.error.noCalendar' };
    const original = this.editing()?.event;
    const attendees: Attendee[] =
      original && this.attendeesPartial()
        ? [...original.attendees]
        : emails.map((email) => {
            const existing = original?.attendees.find((a) => a.email === email);
            return existing ?? { email, partstat: 'NEEDS-ACTION' };
          });
    return {
      calendarId: this.calendarId(),
      title: this.title().trim() || this.i18n.t('cal.editor.noTitle'),
      allDay: this.allDay(),
      start,
      end,
      tzid: this.allDay() ? null : this.tzid(),
      rrule: this.inSeries() ? null : ruleFromChoice(this.repeat(), this.interval(), this.ends(), this.count(), this.untilDate()),
      location: this.location().trim(),
      attendees,
      reminders: this.reminder() >= 0 ? [this.reminder()] : [],
      notes: original && this.notesPartial() ? original.notes : this.notes(),
    };
  }

  protected save(): void {
    if (this.readOnly()) return;
    const draft = this.draft();
    if ('key' in draft) {
      this.error.set(draft);
      return;
    }
    const editing = this.editing();
    if (editing) {
      const undo = this.store.update(editing.uid, draft);
      this.toasts.show(this.i18n.t('cal.toast.eventUpdated'), undo);
    } else {
      const created = this.store.create(draft);
      this.toasts.show(this.i18n.t('cal.toast.eventCreated'), () => this.store.delete(created.uid)());
    }
    this.close();
  }

  protected deleteOccurrence(): void {
    const o = this.editing();
    if (!o) return;
    this.actions.delete(o);
    this.close();
  }

  protected deleteSeries(): void {
    const o = this.editing();
    if (!o) return;
    this.actions.deleteSeries(o);
    this.close();
  }

  protected close(): void {
    this.view.editor.set(null);
  }

  protected onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      this.close();
    } else if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      this.save();
    }
  }
}

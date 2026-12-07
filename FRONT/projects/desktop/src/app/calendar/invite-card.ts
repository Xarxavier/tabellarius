import { ChangeDetectionStrategy, Component, computed, inject, input } from '@angular/core';
import { Badge, Icon, ToastService } from '@tab/ui';

import { I18n, MessageKey, TPipe } from '../i18n';
import { Message, isFlaggedBySecurity } from '../mail/models';
import { CalendarStore, findConflicts } from './calendar-store';
import { CalendarView } from './calendar-view';
import { formatRange } from './format';
import { InviteError, InviteMethod, parseInvite } from './ics';
import { Occurrence, PartStat } from './models';
import { describeRule, expandEvent } from './recurrence';
import { instantOf, offsetMinutes, parseLocal } from './tz';

type Reply = Exclude<PartStat, 'NEEDS-ACTION'>;

/** Label of the user's answer to an invitation. */
export const REPLY_LABELS: Readonly<Record<PartStat, MessageKey>> = {
  ACCEPTED: 'cal.reply.accepted',
  TENTATIVE: 'cal.reply.tentative',
  DECLINED: 'cal.reply.declined',
  'NEEDS-ACTION': 'cal.reply.none',
};

/** Translation of each reason an invitation could not be read. */
const INVITE_ERRORS: Readonly<Record<InviteError, MessageKey>> = {
  'not text': 'cal.ics.notText',
  'too large': 'cal.ics.tooLarge',
  'too many lines': 'cal.ics.tooManyLines',
  'line too long': 'cal.ics.lineTooLong',
  'malformed line': 'cal.ics.malformedLine',
  'nesting too deep': 'cal.ics.nestingTooDeep',
  'more than one event': 'cal.ics.moreThanOneEvent',
  'unbalanced components': 'cal.ics.unbalanced',
  'unterminated component': 'cal.ics.unterminated',
  'not a meeting request': 'cal.ics.notRequest',
  'no event': 'cal.ics.noEvent',
  'missing or invalid UID': 'cal.ics.badUid',
  'missing or unsupported DTSTART': 'cal.ics.badStart',
  'unknown DTSTART time zone': 'cal.ics.unknownStartZone',
  'invalid DTSTART': 'cal.ics.invalidStart',
  'unsupported DTEND': 'cal.ics.unsupportedEnd',
  'unknown DTEND time zone': 'cal.ics.unknownEndZone',
  'invalid DURATION': 'cal.ics.invalidDuration',
  'end before start': 'cal.ics.endBeforeStart',
  'invalid DTEND': 'cal.ics.invalidEnd',
  'unsupported RRULE': 'cal.ics.unsupportedRule',
  'unsupported VTIMEZONE': 'cal.ics.unsupportedZone',
  'too many attendees': 'cal.ics.tooManyAttendees',
};

/** Kicker of each kind of invitation message. */
const KICKERS: Readonly<Record<InviteMethod, MessageKey>> = {
  REQUEST: 'cal.invite.kicker',
  CANCEL: 'cal.invite.cancelledKicker',
  REPLY: 'cal.invite.replyKicker',
};

/**
 * RSVP card for a meeting request found in a message. Nothing is ever added to (or removed from)
 * the calendar automatically; invitations in messages flagged by security cannot be answered from
 * here. Cancellations and attendees' replies are shown for information only.
 */
@Component({
  selector: 'tab-invite-card',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Badge, Icon, TPipe],
  template: `
    @let result = parsed();
    @if (result.ok) {
      @let invite = result.invite;
      <section class="invite" [class.locked]="flagged()" aria-labelledby="inv-title">
        <div class="inv-head">
          <span class="inv-ic" aria-hidden="true"><tab-icon name="calendar" /></span>
          <div class="grow">
            <span class="kick mono">{{ kicker(invite.method) | t }}{{ invite.rrule ? ' · ' + ('cal.invite.series' | t) : '' }}</span>
            <h3 id="inv-title">{{ invite.title }}</h3>
          </div>
          @if (response(); as current) {
            <tab-badge [tone]="current === 'DECLINED' ? 'neutral' : 'ok'">{{ replyText(current) }}</tab-badge>
          }
        </div>
        <dl>
          <dt>{{ 'cal.invite.when' | t }}</dt>
          <dd>
            {{ when() }}
            @if (otherZone(); as tz) {
              <span class="dim"> · {{ 'cal.invite.organizerZone' | t: { tz } }}</span>
            }
          </dd>
          @if (invite.rrule) {
            <dt>{{ 'cal.invite.repeats' | t }}</dt>
            <dd>{{ rule() }}</dd>
          }
          @if (invite.location) {
            <dt>{{ 'cal.invite.where' | t }}</dt>
            <dd>{{ invite.location }}</dd>
          }
          @if (invite.organizer; as organizer) {
            <dt>{{ 'cal.invite.organizer' | t }}</dt>
            <dd class="mono small">{{ organizer.name ? organizer.name + ' · ' : '' }}{{ organizer.email }}</dd>
          }
          @if (invite.method === 'REPLY') {
            @for (attendee of invite.attendees; track $index) {
              <dt>{{ 'cal.invite.reply' | t }}</dt>
              <dd class="mono small">{{ attendee.name ? attendee.name + ' · ' : '' }}{{ attendee.email }} · {{ replyLabel(attendee.partstat) }}</dd>
            }
          } @else if (invite.attendees.length) {
            <dt>{{ 'cal.invite.attendees' | t }}</dt>
            <dd>{{ invite.attendees.length }}</dd>
          }
        </dl>
        @if (conflicts().length) {
          <p class="conflict"><tab-icon name="warning" size="ico-sm" />{{ 'cal.invite.conflicts' | t: { x: conflicts().join(', ') } }}</p>
        }
        @if (invite.method === 'CANCEL') {
          <p class="locked-note" role="status">
            <tab-icon name="warning" size="ico-sm" />
            {{ 'cal.invite.cancelledNote' | t }}
          </p>
        } @else if (invite.method === 'REPLY') {
          <p class="locked-note">{{ 'cal.invite.replyNote' | t }}</p>
        } @else if (flagged()) {
          <p class="locked-note">
            <tab-icon name="spam" size="ico-sm" />
            {{ 'cal.invite.locked' | t }}
          </p>
        } @else {
          <div class="rsvp" role="group" [attr.aria-label]="'cal.invite.replyGroup' | t">
            <button class="btn btn-primary" type="button" (click)="reply('ACCEPTED')" [attr.aria-pressed]="response() === 'ACCEPTED'">
              <tab-icon name="check" />{{ 'cal.invite.accept' | t }}
            </button>
            <button class="btn btn-ghost" type="button" (click)="reply('TENTATIVE')" [attr.aria-pressed]="response() === 'TENTATIVE'">{{ 'cal.invite.tentative' | t }}</button>
            <button class="btn btn-quiet" type="button" (click)="reply('DECLINED')" [attr.aria-pressed]="response() === 'DECLINED'">
              <tab-icon name="x" />{{ 'cal.invite.decline' | t }}
            </button>
          </div>
        }
      </section>
    } @else {
      <p class="unreadable" role="status">
        <tab-icon name="warning" size="ico-sm" />{{ 'cal.invite.unreadable' | t: { reason: errorReason(result.error) } }}
      </p>
    }
  `,
  styleUrl: './invite-card.css',
})
export class InviteCard {
  readonly message = input.required<Message>();
  protected readonly view = inject(CalendarView);
  private readonly store = inject(CalendarStore);
  private readonly toasts = inject(ToastService);
  private readonly i18n = inject(I18n);

  constructor() {
    // The answer and conflicts come from the calendar: load it now.
    this.view.activate();
  }

  protected readonly parsed = computed(() => parseInvite(this.message().invite ?? ''));
  protected readonly flagged = computed(() => isFlaggedBySecurity(this.message()));

  /** The invitation's first occurrence, in the display zone. */
  private readonly first = computed<Occurrence | null>(() => {
    const r = this.parsed();
    if (!r.ok) return null;
    const i = r.invite;
    const tz = i.tzid ?? this.view.displayTz();
    const start = instantOf(parseLocal(i.start), tz);
    const pseudo = {
      ...i,
      calendarId: '',
      exdates: [],
      overrides: {},
      reminders: [],
      myResponse: null,
    };
    return expandEvent(pseudo, new Date(start.getTime() - 1), new Date(start.getTime() + 366 * 86_400_000), this.view.displayTz())[0] ?? null;
  });

  /** The organizer's zone, when its clock differs from the display zone at the meeting's start. */
  protected readonly otherZone = computed(() => {
    const r = this.parsed();
    const o = this.first();
    if (!r.ok || !r.invite.tzid || !o) return null;
    const tz = r.invite.tzid;
    return offsetMinutes(o.start, tz) === offsetMinutes(o.start, this.view.displayTz()) ? null : tz;
  });

  protected readonly when = computed(() => {
    const o = this.first();
    return o ? formatRange(o, this.view.displayTz(), this.i18n) : '';
  });

  protected readonly rule = computed(() => {
    const r = this.parsed();
    return r.ok ? describeRule(r.invite.rrule, this.i18n) : '';
  });

  protected readonly response = computed(() => {
    const r = this.parsed();
    return r.ok ? (this.store.events().find((e) => e.uid === r.invite.uid)?.myResponse ?? null) : null;
  });

  protected readonly conflicts = computed(() => {
    const r = this.parsed();
    const o = this.first();
    if (!r.ok || r.invite.method !== 'REQUEST' || !o || o.allDay) return [];
    return findConflicts(this.store.events(), o.start, o.end, this.view.displayTz(), o.uid).map((c) => c.event.title);
  });

  /** Badge text of the current answer ("ACCEPTED"). */
  protected replyText(reply: PartStat): string {
    return this.i18n.t(REPLY_LABELS[reply]).toLocaleUpperCase(this.i18n.locale());
  }

  protected kicker(method: InviteMethod): MessageKey {
    return KICKERS[method];
  }

  protected replyLabel(partstat: PartStat): string {
    return this.i18n.t(REPLY_LABELS[partstat]);
  }

  protected errorReason(error: InviteError): string {
    return this.i18n.t(INVITE_ERRORS[error]);
  }

  protected reply(reply: Reply): void {
    const r = this.parsed();
    if (!r.ok || r.invite.method !== 'REQUEST' || this.flagged()) return;
    const undo = this.store.respond(r.invite, reply, this.message().accountId);
    const calendar = this.store.calendars().find((c) => c.id === this.store.events().find((e) => e.uid === r.invite.uid)?.calendarId);
    const name = calendar?.name ?? this.i18n.t('cal.toast.yourCalendar');
    this.toasts.show(
      reply === 'DECLINED'
        ? this.i18n.t('cal.toast.declined')
        : this.i18n.t(reply === 'ACCEPTED' ? 'cal.toast.accepted' : 'cal.toast.tentative', { calendar: name }),
      undo,
    );
  }
}

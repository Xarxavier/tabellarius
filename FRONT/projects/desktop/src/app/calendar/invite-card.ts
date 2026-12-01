import { ChangeDetectionStrategy, Component, computed, inject, input } from '@angular/core';
import { Badge, Icon, ToastService } from '@tab/ui';

import { Message, isFlaggedBySecurity } from '../mail/models';
import { CalendarStore, findConflicts } from './calendar-store';
import { CalendarView } from './calendar-view';
import { formatRange } from './format';
import { parseInvite } from './ics';
import { Occurrence, PartStat } from './models';
import { describeRule, expandEvent } from './recurrence';
import { instantOf, parseLocal } from './tz';

type Reply = Exclude<PartStat, 'NEEDS-ACTION'>;

const REPLY_TEXT: Record<Reply, string> = {
  ACCEPTED: 'Accepted',
  TENTATIVE: 'Tentatively accepted',
  DECLINED: 'Declined',
};

/**
 * RSVP card for a meeting request found in a message. Nothing is ever added to the calendar
 * automatically; invitations in messages flagged by security cannot be answered from here.
 */
@Component({
  selector: 'tab-invite-card',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Badge, Icon],
  template: `
    @let result = parsed();
    @if (result.ok) {
      @let invite = result.invite;
      <section class="invite" [class.locked]="flagged()" aria-labelledby="inv-title">
        <div class="inv-head">
          <span class="inv-ic" aria-hidden="true"><tab-icon name="calendar" /></span>
          <div class="grow">
            <span class="kick mono">MEETING INVITATION{{ invite.rrule ? ' · SERIES' : '' }}</span>
            <h3 id="inv-title">{{ invite.title }}</h3>
          </div>
          @if (response(); as current) {
            <tab-badge [tone]="current === 'DECLINED' ? 'neutral' : 'ok'">{{ replyText(current).toUpperCase() }}</tab-badge>
          }
        </div>
        <dl>
          <dt>When</dt>
          <dd>
            {{ when() }}
            @if (invite.tzid && invite.tzid !== view.displayTz()) {
              <span class="dim"> · organizer’s zone {{ invite.tzid }}</span>
            }
          </dd>
          @if (invite.rrule) {
            <dt>Repeats</dt>
            <dd>{{ rule() }}</dd>
          }
          @if (invite.location) {
            <dt>Where</dt>
            <dd>{{ invite.location }}</dd>
          }
          @if (invite.organizer; as organizer) {
            <dt>Organizer</dt>
            <dd class="mono small">{{ organizer.name ? organizer.name + ' · ' : '' }}{{ organizer.email }}</dd>
          }
          @if (invite.attendees.length) {
            <dt>Attendees</dt>
            <dd>{{ invite.attendees.length }}</dd>
          }
        </dl>
        @if (conflicts().length) {
          <p class="conflict"><tab-icon name="warning" size="ico-sm" />Conflicts with {{ conflicts().join(', ') }}</p>
        }
        @if (flagged()) {
          <p class="locked-note">
            <tab-icon name="spam" size="ico-sm" />
            This invitation came in a message flagged by security. It was not added to your calendar and can’t be
            answered from here. If you trust the sender, use “I trust this sender” above.
          </p>
        } @else {
          <div class="rsvp" role="group" aria-label="Reply to the invitation">
            <button class="btn btn-primary" type="button" (click)="reply('ACCEPTED')" [attr.aria-pressed]="response() === 'ACCEPTED'">
              <tab-icon name="check" />Accept
            </button>
            <button class="btn btn-ghost" type="button" (click)="reply('TENTATIVE')" [attr.aria-pressed]="response() === 'TENTATIVE'">Tentative</button>
            <button class="btn btn-quiet" type="button" (click)="reply('DECLINED')" [attr.aria-pressed]="response() === 'DECLINED'">
              <tab-icon name="x" />Decline
            </button>
          </div>
        }
      </section>
    } @else {
      <p class="unreadable" role="status">
        <tab-icon name="warning" size="ico-sm" />This message has a calendar invitation that could not be read safely ({{ result.error }}).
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

  protected readonly when = computed(() => {
    const o = this.first();
    return o ? formatRange(o, this.view.displayTz()) : '';
  });

  protected readonly rule = computed(() => {
    const r = this.parsed();
    return r.ok ? describeRule(r.invite.rrule) : '';
  });

  protected readonly response = computed(() => {
    const r = this.parsed();
    return r.ok ? (this.store.events().find((e) => e.uid === r.invite.uid)?.myResponse ?? null) : null;
  });

  protected readonly conflicts = computed(() => {
    const o = this.first();
    if (!o || o.allDay) return [];
    return findConflicts(this.store.events(), o.start, o.end, this.view.displayTz(), o.uid).map((c) => c.event.title);
  });

  protected replyText(reply: PartStat): string {
    return reply === 'NEEDS-ACTION' ? 'No answer' : REPLY_TEXT[reply];
  }

  protected reply(reply: Reply): void {
    const r = this.parsed();
    if (!r.ok || this.flagged()) return;
    const undo = this.store.respond(r.invite, reply, this.message().accountId);
    const calendar = this.store.calendars().find((c) => c.id === this.store.events().find((e) => e.uid === r.invite.uid)?.calendarId);
    this.toasts.show(
      reply === 'DECLINED' ? 'Declined — kept off your calendar' : `${REPLY_TEXT[reply]} — in ${calendar?.name ?? 'your calendar'}`,
      undo,
    );
  }
}

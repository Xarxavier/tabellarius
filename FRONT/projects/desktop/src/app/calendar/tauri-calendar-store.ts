import { DestroyRef, inject, Injectable, signal } from '@angular/core';
import { ToastService } from '@tab/ui';

import { errorCodeOf, I18n, MessageKey } from '../i18n';
import { Undo } from '../mail/mail-store';
import { UNDO_WINDOW_MS } from '../mail/tauri-mail-store';
import { TauriBridge } from '../tauri-bridge';
import { canEdit, CalendarStore, DISPLAY_TIME_ZONE, MoveScope, newUid } from './calendar-store';
import { Invite } from './ics';
import { Calendar, CalendarEvent, EventDraft, PartStat } from './models';
import { formatLocal, instantOf, isValidTimeZone, offsetMinutes, parseLocal, wallTimeOf } from './tz';
import { WINDOWS_ZONES } from './windows-zones';

const DAY_MS = 86_400_000;
/** Loaded around the date the calendar shows. */
const DAYS_BEFORE = 60;
const DAYS_AFTER = 180;

const NOTHING: Undo = () => undefined;

function once(fn: () => void): Undo {
  let done = false;
  return () => {
    if (done) return;
    done = true;
    fn();
  };
}

/** An event as the desktop side sends it: times in UTC plus the zone the event was written in. */
export interface ProviderEvent extends CalendarEvent {
  /** The provider's name of the event's own zone (IANA or Windows, e.g. "Romance Standard Time"). */
  readonly originalTimeZone?: string | null;
}

interface CalendarLoad {
  readonly calendars: readonly Calendar[];
  readonly events: readonly ProviderEvent[];
}

/**
 * The IANA zone of a provider zone name (IANA, or Windows through CLDR); null when unknown. A
 * Windows name stands for several IANA zones ("Romance Standard Time": Paris, Madrid, Brussels…);
 * the user's own zone is used when it keeps the same clock as CLDR's choice.
 */
export function zoneFromProvider(name: string | null | undefined, preferred?: string): string | null {
  if (!name) return null;
  const zone = WINDOWS_ZONES[name] ?? name;
  if (!isValidTimeZone(zone)) return null;
  if (preferred && preferred !== zone && WINDOWS_ZONES[name] && isValidTimeZone(preferred) && sameClock(zone, preferred)) {
    return preferred;
  }
  return zone;
}

/** Same UTC offsets through this year and next (standard and daylight time, both changes). */
function sameClock(a: string, b: string): boolean {
  const year = new Date().getUTCFullYear();
  for (let month = 0; month < 24; month++) {
    for (const day of [1, 8, 15, 22]) {
      const at = new Date(Date.UTC(year, month, day, 12));
      if (offsetMinutes(at, a) !== offsetMinutes(at, b)) return false;
    }
  }
  return true;
}

/**
 * Shows a provider event on the wall clock of its own zone (a 10:00 Madrid meeting is edited as
 * 10:00 Europe/Madrid, not 09:00 UTC), so edits and moves keep the zone the organizer chose.
 */
export function fromProvider(raw: ProviderEvent, preferredZone?: string): CalendarEvent {
  const { originalTimeZone, ...event } = raw;
  if (event.allDay || event.tzid !== 'UTC') return event;
  const zone = zoneFromProvider(originalTimeZone, preferredZone);
  if (!zone || zone === 'UTC') return event;
  const inZone = (wall: string) => formatLocal(wallTimeOf(instantOf(parseLocal(wall), 'UTC'), zone));
  return { ...event, start: inZone(event.start), end: inZone(event.end), tzid: zone };
}

/** The instants of wall-clock times in a zone, for zones the provider cannot name. */
function instants(start: string, end: string, tzid: string | null): { startUtc?: string; endUtc?: string } {
  if (!tzid) return {};
  return {
    startUtc: instantOf(parseLocal(start), tzid).toISOString(),
    endUtc: instantOf(parseLocal(end), tzid).toISOString(),
  };
}

function draftOf(event: CalendarEvent): EventDraft {
  return {
    calendarId: event.calendarId,
    title: event.title,
    allDay: event.allDay,
    start: event.start,
    end: event.end,
    tzid: event.tzid,
    rrule: event.rrule,
    location: event.location,
    attendees: event.attendees,
    reminders: event.reminders,
    notes: event.notes,
  };
}

/**
 * Calendar over the desktop side (CalDAV / Microsoft Graph through Tauri commands). Events
 * arrive as concrete instances for a window of dates; changes are immediate in the UI and
 * reverted with a toast when the command fails. Deleting waits for the undo window.
 */
@Injectable()
export class TauriCalendarStore extends CalendarStore {
  private readonly bridge = inject(TauriBridge);
  private readonly toasts = inject(ToastService);
  private readonly undoWindow = inject(UNDO_WINDOW_MS);
  private readonly i18n = inject(I18n);
  /**
   * The zone the calendar is shown in: all-day events are written as midnights in it, and it names
   * provider zones that keep its clock (Madrid rather than Paris for "Romance Standard Time").
   */
  private readonly allDayZone = inject(DISPLAY_TIME_ZONE);
  private readonly fromProvider = (raw: ProviderEvent) => fromProvider(raw, this.allDayZone);

  private readonly cals = signal<readonly Calendar[]>([]);
  private readonly all = signal<readonly CalendarEvent[]>([]);
  readonly calendars = this.cals.asReadonly();
  readonly events = this.all.asReadonly();

  /** Visibility is UI state, kept here across reloads. */
  private readonly hiddenCalendars = new Set<string>();
  /** Deleted in the UI while the delete waits. */
  private readonly hidden = new Set<string>();
  /** Temporary uid of an event being created → the provider's id once known. */
  private readonly creating = new Map<string, Promise<string | null>>();
  /** Temporary uid → provider id, for undos holding the temporary one. */
  private readonly aliases = new Map<string, string>();
  private window: { from: Date; to: Date } | null = null;

  /**
   * Loads nothing until a view asks for dates (`ensureRange`, from `CalendarView` once the
   * calendar is used): starting the app makes no calendar requests.
   */
  constructor() {
    super();
    const unlisten = this.bridge.listen('calendar://changed', () => void this.reload());
    inject(DestroyRef).onDestroy(() => void unlisten.then((stop) => stop()));
  }

  override ensureRange(from: Date, to: Date): void {
    const w = this.window;
    if (w && from >= w.from && to <= w.to) return;
    this.loadAround(from);
  }

  private loadAround(date: Date): void {
    this.window = {
      from: new Date(date.getTime() - DAYS_BEFORE * DAY_MS),
      to: new Date(date.getTime() + DAYS_AFTER * DAY_MS),
    };
    void this.reload();
  }

  async reload(): Promise<void> {
    const w = this.window;
    if (!w) return;
    try {
      const { calendars, events } = await this.bridge.invoke<CalendarLoad>('calendar_load', {
        from: w.from.toISOString(),
        to: w.to.toISOString(),
      });
      if (w !== this.window) return; // a newer window is loading
      this.cals.set(calendars.map((c) => ({ ...c, visible: !this.hiddenCalendars.has(c.id) })));
      const pending = this.all().filter((e) => this.creating.has(e.uid));
      this.all.set([...events.map(this.fromProvider).filter((e) => !this.hidden.has(e.uid)), ...pending]);
    } catch (error) {
      this.toasts.show(this.failure('cal.toast.loadFailed', error));
    }
  }

  private find(uid: string): CalendarEvent | undefined {
    return this.all().find((e) => e.uid === uid);
  }

  /** Replaces (or adds, or removes) an event locally; the result puts the previous one back. */
  private replace(uid: string, next: CalendarEvent | null): () => void {
    const before = this.find(uid);
    this.all.update((list) =>
      next ? (before ? list.map((e) => (e.uid === uid ? next : e)) : [...list, next]) : list.filter((e) => e.uid !== uid),
    );
    return () =>
      this.all.update((list) => {
        const without = list.filter((e) => e.uid !== uid && e.uid !== next?.uid);
        return before ? [...without, before] : without;
      });
  }

  /** The provider id of an event (waits when it is still being created). */
  private async realUid(uid: string): Promise<string | null> {
    const pending = this.creating.get(uid);
    return pending ? pending : uid;
  }

  /** The uid the UI knows the event by now. */
  private current(uid: string): string {
    return this.aliases.get(uid) ?? uid;
  }

  /** "Couldn’t move the event: <reason>", in the active language. */
  private failure(what: MessageKey, error: unknown): string {
    return this.i18n.t('cal.toast.failed', { what: this.i18n.t(what), error: this.i18n.error(error) });
  }

  /** The draft as the desktop side takes it: all-day zone, or the instants of timed times. */
  private wire(draft: EventDraft): EventDraft & { startUtc?: string; endUtc?: string } {
    if (draft.allDay) return { ...draft, tzid: this.allDayZone };
    return { ...draft, ...instants(draft.start, draft.end, draft.tzid ?? 'UTC') };
  }

  /** Arguments of `calendar_move`: the event keeps its zone and its calendar. */
  private moveArgs(id: string, event: CalendarEvent, start: string, end: string) {
    return {
      uid: id,
      start,
      end,
      tzid: event.tzid,
      calendarId: event.calendarId,
      ...(event.allDay ? {} : instants(start, end, event.tzid ?? 'UTC')),
    };
  }

  /** Invitations are read-only: says so and changes nothing. */
  private refuse(event: CalendarEvent): boolean {
    if (canEdit(event)) return false;
    this.toasts.show(this.i18n.t('cal.toast.organizerOnly'));
    return true;
  }

  private fail(failure: MessageKey, error: unknown, restore: () => void): void {
    restore();
    this.toasts.show(this.failure(failure, error));
    // Changed elsewhere since it was read: show the event as it is now.
    if (errorCodeOf(error) === 'tabMailConflict') void this.reload();
  }

  /** Runs an undo's command; on failure says so and reloads the truth. */
  private follow(run: () => Promise<unknown>, failure: MessageKey): void {
    run().catch((error) => {
      this.toasts.show(this.failure(failure, error));
      void this.reload();
    });
  }

  setVisible(calendarId: string, visible: boolean): void {
    if (visible) this.hiddenCalendars.delete(calendarId);
    else this.hiddenCalendars.add(calendarId);
    this.cals.update((list) => list.map((c) => (c.id === calendarId ? { ...c, visible } : c)));
  }

  create(draft: EventDraft): CalendarEvent {
    const event: CalendarEvent = {
      uid: newUid(),
      ...draft,
      exdates: [],
      overrides: {},
      organizer: null,
      sequence: 0,
      myResponse: null,
    };
    const restore = this.replace(event.uid, event);
    const created = this.bridge
      .invoke<ProviderEvent>('calendar_create', { calendarId: draft.calendarId, draft: this.wire(draft) })
      .then(
        (raw) => {
          const saved = this.fromProvider(raw);
          this.creating.delete(event.uid);
          this.aliases.set(event.uid, saved.uid);
          if (this.find(event.uid)) this.all.update((list) => [...list.filter((e) => e.uid !== event.uid && e.uid !== saved.uid), saved]);
          return saved.uid;
        },
        (error) => {
          this.creating.delete(event.uid);
          this.fail('cal.toast.createFailed', error, restore);
          return null;
        },
      );
    this.creating.set(event.uid, created);
    return event;
  }

  update(uid: string, draft: EventDraft): Undo {
    uid = this.current(uid);
    const existing = this.find(uid);
    if (!existing || this.refuse(existing)) return NOTHING;
    const restore = this.replace(uid, { ...existing, ...draft, sequence: existing.sequence + 1 });
    const run = async () => {
      const id = await this.realUid(uid);
      if (!id) return;
      const saved = this.fromProvider(await this.bridge.invoke<ProviderEvent>('calendar_update', { uid: id, draft: this.wire(draft) }));
      this.all.update((list) => list.map((e) => (e.uid === uid ? saved : e)));
    };
    run().catch((error) => this.fail('cal.toast.updateFailed', error, restore));
    return once(() => {
      restore();
      this.follow(async () => {
        const id = await this.realUid(uid);
        if (id) await this.bridge.invoke('calendar_update', { uid: id, draft: this.wire(draftOf(existing)) });
      }, 'cal.toast.undoFailed');
    });
  }

  delete(uid: string): Undo {
    uid = this.current(uid);
    const existing = this.find(uid);
    if (!existing) return NOTHING;
    const restore = this.replace(uid, null);
    this.hidden.add(uid);
    let waiting = true;
    const timer = setTimeout(() => {
      waiting = false;
      const run = async () => {
        const id = await this.realUid(uid);
        if (id) await this.bridge.invoke('calendar_delete', { uid: id });
      };
      run().then(
        () => this.hidden.delete(uid),
        (error) => {
          this.hidden.delete(uid);
          this.fail('cal.toast.deleteFailed', error, restore);
        },
      );
    }, this.undoWindow);
    return () => {
      if (!waiting) return;
      waiting = false;
      clearTimeout(timer);
      this.hidden.delete(uid);
      restore();
    };
  }

  /** Events here are concrete instances: removing the occurrence removes that instance. */
  deleteOccurrence(uid: string, _recurrenceId: string): Undo {
    return this.delete(uid);
  }

  /**
   * Events here are concrete instances: both scopes move that instance, in the event's own zone
   * and calendar.
   */
  move(uid: string, _recurrenceId: string, start: string, end: string, _scope: MoveScope): Undo {
    uid = this.current(uid);
    const existing = this.find(uid);
    if (!existing || this.refuse(existing)) return NOTHING;
    if (end <= start) throw new Error('an event must end after it starts');
    const restore = this.replace(uid, { ...existing, start, end, sequence: existing.sequence + 1 });
    const run = async () => {
      const id = await this.realUid(uid);
      if (!id) return;
      const saved = this.fromProvider(await this.bridge.invoke<ProviderEvent>('calendar_move', this.moveArgs(id, existing, start, end)));
      this.all.update((list) => list.map((e) => (e.uid === uid ? saved : e)));
    };
    run().catch((error) => this.fail('cal.toast.moveFailed', error, restore));
    return once(() => {
      restore();
      this.follow(async () => {
        const id = await this.realUid(uid);
        if (id) await this.bridge.invoke('calendar_move', this.moveArgs(id, existing, existing.start, existing.end));
      }, 'cal.toast.undoFailed');
    });
  }

  respond(invite: Invite, response: Exclude<PartStat, 'NEEDS-ACTION'>, accountId: string): Undo {
    const calendar =
      this.cals().find((c) => c.accountId === accountId && c.isDefault) ?? this.cals().find((c) => c.accountId === accountId);
    const existing = this.find(invite.uid);
    if (!calendar && !existing) {
      this.toasts.show(this.i18n.t('cal.toast.noCalendar'));
      return NOTHING;
    }
    const event: CalendarEvent = existing
      ? { ...existing, myResponse: response }
      : {
          uid: invite.uid,
          calendarId: calendar!.id,
          title: invite.title,
          allDay: invite.allDay,
          start: invite.start,
          end: invite.end,
          tzid: invite.tzid,
          rrule: invite.rrule,
          exdates: [],
          overrides: {},
          location: invite.location,
          organizer: invite.organizer,
          attendees: invite.attendees,
          reminders: [15],
          notes: invite.notes,
          sequence: invite.sequence,
          myResponse: response,
        };
    const restore = this.replace(invite.uid, event);
    this.bridge
      .invoke('calendar_respond', { accountId, icalUid: invite.uid, response })
      .catch((error) => this.fail('cal.toast.respondFailed', error, restore));
    const previous = existing?.myResponse;
    return once(() => {
      restore();
      // A reply already sent can only be replaced by another reply.
      if (previous && previous !== 'NEEDS-ACTION') {
        this.follow(
          () => this.bridge.invoke('calendar_respond', { accountId, icalUid: invite.uid, response: previous }),
          'cal.toast.undoFailed',
        );
      }
    });
  }
}

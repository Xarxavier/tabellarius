// RRULE parsing and occurrence expansion. Recurrence is computed on wall-clock time in the
// event's zone (a 09:00 weekly meeting stays at 09:00 across DST), then converted to instants.

import type { CalendarText } from './format';
import { CalendarEvent, Frequency, Occurrence, RecurrenceRule, Weekday, WEEKDAYS } from './models';
import {
  addDaysLocal,
  addMinutesLocal,
  daysInMonth,
  diffMinutesLocal,
  formatLocal,
  instantOf,
  parseLocal,
  WallTime,
  wallTimeOf,
  weekdayIndex,
} from './tz';

/** Hard cap on generated candidates per event and range, whatever the rule says. */
export const MAX_EXPANSION_STEPS = 10_000;

const FREQS: readonly Frequency[] = ['DAILY', 'WEEKLY', 'MONTHLY', 'YEARLY'];

function parseUntil(value: string): string {
  const m = /^(\d{4})(\d{2})(\d{2})(?:T(\d{2})(\d{2})(\d{2})Z?)?$/.exec(value);
  if (!m) throw new Error(`invalid UNTIL: ${value}`);
  const [, y, mo, d, h = '23', mi = '59', s = '59'] = m;
  return new Date(Date.UTC(+y!, +mo! - 1, +d!, +h, +mi, +s)).toISOString();
}

/** Parses an RRULE value ("FREQ=WEEKLY;BYDAY=MO,WE;COUNT=10"). Unsupported parts throw. */
export function parseRRule(value: string): RecurrenceRule {
  if (value.length > 512) throw new Error('RRULE too long');
  const parts = new Map<string, string>();
  for (const part of value.trim().split(';')) {
    if (!part) continue;
    const [key, val] = part.split('=');
    if (!key || val === undefined) throw new Error(`invalid RRULE part: ${part}`);
    parts.set(key.toUpperCase(), val.toUpperCase());
  }
  const freq = parts.get('FREQ') as Frequency | undefined;
  if (!freq || !FREQS.includes(freq)) throw new Error('unsupported FREQ');
  const interval = parts.has('INTERVAL') ? Number(parts.get('INTERVAL')) : 1;
  if (!Number.isInteger(interval) || interval < 1 || interval > 999) throw new Error('invalid INTERVAL');
  const rule: { -readonly [K in keyof RecurrenceRule]: RecurrenceRule[K] } = { freq, interval };
  if (parts.has('BYDAY')) {
    const days = parts.get('BYDAY')!.split(',');
    if (!days.every((d) => WEEKDAYS.includes(d as Weekday))) throw new Error('unsupported BYDAY');
    rule.byDay = days as Weekday[];
  }
  if (parts.has('COUNT')) {
    const count = Number(parts.get('COUNT'));
    if (!Number.isInteger(count) || count < 1 || count > 5000) throw new Error('invalid COUNT');
    rule.count = count;
  }
  if (parts.has('UNTIL')) rule.until = parseUntil(parts.get('UNTIL')!);
  for (const key of parts.keys()) {
    if (!['FREQ', 'INTERVAL', 'BYDAY', 'COUNT', 'UNTIL', 'WKST'].includes(key)) {
      throw new Error(`unsupported RRULE part: ${key}`);
    }
  }
  return rule;
}

export function formatRRule(rule: RecurrenceRule): string {
  const parts = [`FREQ=${rule.freq}`];
  if (rule.interval !== 1) parts.push(`INTERVAL=${rule.interval}`);
  if (rule.byDay?.length) parts.push(`BYDAY=${rule.byDay.join(',')}`);
  if (rule.count) parts.push(`COUNT=${rule.count}`);
  if (rule.until) parts.push(`UNTIL=${rule.until.replace(/[-:]/g, '').replace(/\.\d{3}/, '')}`);
  return parts.join(';');
}

/** Weekday name ("Mon", "lun") of an RRULE day in the active language. */
function weekdayName(day: Weekday, text: CalendarText): string {
  // 2024-01-01 was a Monday; WEEKDAYS runs Monday to Sunday.
  const date = new Date(Date.UTC(2024, 0, 1 + WEEKDAYS.indexOf(day), 12));
  return text.dateFormat({ weekday: 'short', timeZone: 'UTC' }).format(date);
}

/** Plain-language summary for the editor and the event sheet, in the active language. */
export function describeRule(rule: RecurrenceRule | null, text: CalendarText): string {
  if (!rule) return text.t('cal.rule.none');
  const n = rule.interval;
  let summary: string;
  switch (rule.freq) {
    case 'DAILY':
      summary = text.t('cal.rule.daily', { n });
      break;
    case 'WEEKLY': {
      const days = rule.byDay ?? [];
      summary =
        days.length === 5 && ['MO', 'TU', 'WE', 'TH', 'FR'].every((d) => days.includes(d as Weekday))
          ? text.t('cal.rule.weekdays')
          : days.length
            ? text.t('cal.rule.onDays', {
                rule: text.t('cal.rule.weekly', { n }),
                days: days.map((d) => weekdayName(d, text)).join(', '),
              })
            : text.t('cal.rule.weekly', { n });
      break;
    }
    case 'MONTHLY':
      summary = text.t('cal.rule.monthly', { n });
      break;
    case 'YEARLY':
      summary = text.t('cal.rule.yearly', { n });
      break;
  }
  if (rule.count) summary = text.t('cal.rule.count', { rule: summary, n: rule.count });
  if (rule.until) {
    const date = text.dateFormat({ day: 'numeric', month: 'short', year: 'numeric', timeZone: 'UTC' }).format(new Date(rule.until));
    summary = text.t('cal.rule.until', { rule: summary, date });
  }
  return summary;
}

/** Candidate occurrence starts (wall clock) of a rule, in order, from DTSTART. */
function* candidates(rule: RecurrenceRule, dtstart: WallTime, skipBefore: WallTime | null): Generator<WallTime> {
  const step = rule.interval;
  switch (rule.freq) {
    case 'DAILY': {
      let k = 0;
      if (skipBefore && !rule.count) k = Math.max(0, Math.floor(diffMinutesLocal(dtstart, skipBefore) / 1440 / step) - 1);
      for (;; k++) yield addDaysLocal(dtstart, k * step);
    }
    case 'WEEKLY': {
      const days = (rule.byDay?.length ? rule.byDay : [WEEKDAYS[weekdayIndex(dtstart)]!])
        .map((d) => WEEKDAYS.indexOf(d))
        .sort((a, b) => a - b);
      const weekStart = addDaysLocal(dtstart, -weekdayIndex(dtstart));
      let k = 0;
      if (skipBefore && !rule.count) k = Math.max(0, Math.floor(diffMinutesLocal(weekStart, skipBefore) / 10_080 / step) - 1);
      for (;; k++) {
        const week = addDaysLocal(weekStart, k * 7 * step);
        for (const d of days) {
          const day = addDaysLocal(week, d);
          if (diffMinutesLocal(dtstart, day) >= 0) yield day;
        }
      }
    }
    case 'MONTHLY': {
      let k = 0;
      if (skipBefore && !rule.count) {
        const months = (skipBefore.year - dtstart.year) * 12 + (skipBefore.month - dtstart.month);
        k = Math.max(0, Math.floor(months / step) - 1);
      }
      for (;; k++) {
        const index = dtstart.month - 1 + k * step;
        const year = dtstart.year + Math.floor(index / 12);
        const month = (index % 12) + 1;
        // RFC 5545: months without that day (e.g. the 31st) are skipped, not clamped.
        if (dtstart.day <= daysInMonth(year, month)) yield { ...dtstart, year, month };
        else yield { ...dtstart, year, month: 0 };
      }
    }
    case 'YEARLY': {
      for (let k = 0; ; k++) {
        const year = dtstart.year + k * step;
        if (dtstart.day <= daysInMonth(year, dtstart.month)) yield { ...dtstart, year };
        else yield { ...dtstart, year, month: 0 };
      }
    }
  }
}

function toInstant(local: string, event: CalendarEvent, floatingTz: string): Date {
  return instantOf(parseLocal(local), event.tzid ?? floatingTz);
}

/**
 * Occurrences of an event overlapping [from, to). `floatingTz` is the zone used to place
 * floating (all-day) events: the display zone.
 */
export function expandEvent(event: CalendarEvent, from: Date, to: Date, floatingTz: string): Occurrence[] {
  const dtstart = parseLocal(event.start);
  const duration = diffMinutesLocal(dtstart, parseLocal(event.end));
  const out: Occurrence[] = [];

  const emit = (recurrenceId: string, startLocal: string, endLocal: string) => {
    const start = toInstant(startLocal, event, floatingTz);
    const end = toInstant(endLocal, event, floatingTz);
    if (end > from && start < to) {
      out.push({
        key: `${event.uid}|${recurrenceId}`,
        uid: event.uid,
        recurrenceId,
        start,
        end,
        allDay: event.allDay,
        startDate: event.allDay ? startLocal.slice(0, 10) : undefined,
        endDate: event.allDay ? endLocal.slice(0, 10) : undefined,
        event,
      });
    }
  };

  const rule = event.rrule;
  if (!rule) {
    emit(event.start, event.start, event.end);
    return out;
  }

  const until = rule.until ? new Date(rule.until) : null;
  const exdates = new Set(event.exdates);
  // Start generating a little before the range (durations, overrides moved earlier).
  const skipBefore = new Date(from.getTime() - Math.max(duration, 0) * 60_000 - 7 * 86_400_000);
  const tz = event.tzid ?? floatingTz;
  const skip = skipBefore > instantOf(dtstart, tz) ? wallTimeOf(skipBefore, tz) : null;

  let produced = 0;
  let steps = 0;
  for (const wall of candidates(rule, dtstart, skip)) {
    if (++steps > MAX_EXPANSION_STEPS) break;
    if (wall.month === 0) continue; // nonexistent date (skipped month/year)
    const local = formatLocal(wall);
    const start = toInstant(local, event, floatingTz);
    if (until && start > until) break;
    if (rule.count && produced >= rule.count) break;
    produced++;
    const override = event.overrides[local];
    // Past the range: only an override moved back into it could still matter.
    if (start >= to && !override) {
      if (start.getTime() - to.getTime() > 31 * 86_400_000) break;
      continue;
    }
    if (exdates.has(local)) continue;
    if (override) emit(local, override.start, override.end);
    else emit(local, local, formatLocal(addMinutesLocal(wall, duration)));
  }
  return out;
}

/** Occurrences of many events, sorted by start. */
export function expandAll(events: readonly CalendarEvent[], from: Date, to: Date, floatingTz: string): Occurrence[] {
  return events
    .flatMap((e) => expandEvent(e, from, to, floatingTz))
    .sort((a, b) => a.start.getTime() - b.start.getTime() || a.end.getTime() - b.end.getTime());
}

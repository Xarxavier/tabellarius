import { Occurrence } from './models';
import { wallTimeOf, DATE_LOCALE } from './tz';

const pad = (n: number) => String(n).padStart(2, '0');

/** "09:30" from minutes since midnight. */
export function formatClockMinutes(minutes: number): string {
  const m = ((minutes % 1440) + 1440) % 1440;
  return `${pad(Math.floor(m / 60))}:${pad(m % 60)}`;
}

/** Full time range of an occurrence in a zone, e.g. "Thu 3 Dec, 10:00 – 11:00". */
export function formatRange(o: Occurrence, tz: string): string {
  if (o.allDay) {
    const fmt = (date: string) =>
      new Intl.DateTimeFormat(DATE_LOCALE, { weekday: 'short', day: 'numeric', month: 'short', timeZone: 'UTC' }).format(
        new Date(date + 'T12:00:00Z'),
      );
    const last = new Date(new Date(o.endDate! + 'T12:00:00Z').getTime() - 86_400_000).toISOString().slice(0, 10);
    return last === o.startDate ? `${fmt(o.startDate!)} · all day` : `${fmt(o.startDate!)} – ${fmt(last)} · all day`;
  }
  const day = new Intl.DateTimeFormat(DATE_LOCALE, { weekday: 'short', day: 'numeric', month: 'short', timeZone: tz }).format(o.start);
  const s = wallTimeOf(o.start, tz);
  const e = wallTimeOf(o.end, tz);
  return `${day}, ${pad(s.hour)}:${pad(s.minute)} – ${pad(e.hour)}:${pad(e.minute)}`;
}

/** Accessible label of an event block. */
export function occurrenceLabel(o: Occurrence, tz: string): string {
  const parts = [o.event.title, formatRange(o, tz)];
  if (o.event.location) parts.push(o.event.location);
  if (o.event.rrule) parts.push('repeats');
  if (o.event.myResponse === 'TENTATIVE') parts.push('tentative');
  return parts.join(', ');
}

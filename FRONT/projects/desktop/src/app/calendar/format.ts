import type { I18n } from '../i18n';
import { Occurrence } from './models';
import { wallTimeOf } from './tz';

/**
 * What calendar formatting needs from the active language: messages and date formats for its
 * locale. `I18n` satisfies it; calling these helpers inside a `computed` or a template makes the
 * result follow a language switch.
 */
export type CalendarText = Pick<I18n, 't' | 'dateFormat'>;

const pad = (n: number) => String(n).padStart(2, '0');

/** "09:30" from minutes since midnight. */
export function formatClockMinutes(minutes: number): string {
  const m = ((minutes % 1440) + 1440) % 1440;
  return `${pad(Math.floor(m / 60))}:${pad(m % 60)}`;
}

/** First letter in upper case (Spanish month and weekday names are lower case in running text). */
export function capitalize(text: string): string {
  return text.charAt(0).toLocaleUpperCase() + text.slice(1);
}

/** Full time range of an occurrence in a zone, e.g. "Thu 3 Dec, 10:00 – 11:00". */
export function formatRange(o: Occurrence, tz: string, text: CalendarText): string {
  if (o.allDay) {
    const format = text.dateFormat({ weekday: 'short', day: 'numeric', month: 'short', timeZone: 'UTC' });
    const fmt = (date: string) => format.format(new Date(date + 'T12:00:00Z'));
    const last = new Date(new Date(o.endDate! + 'T12:00:00Z').getTime() - 86_400_000).toISOString().slice(0, 10);
    const allDay = text.t('cal.allDay');
    return last === o.startDate ? `${fmt(o.startDate!)} · ${allDay}` : `${fmt(o.startDate!)} – ${fmt(last)} · ${allDay}`;
  }
  const day = text.dateFormat({ weekday: 'short', day: 'numeric', month: 'short', timeZone: tz }).format(o.start);
  const s = wallTimeOf(o.start, tz);
  const e = wallTimeOf(o.end, tz);
  return `${day}, ${pad(s.hour)}:${pad(s.minute)} – ${pad(e.hour)}:${pad(e.minute)}`;
}

/** Accessible label of an event block. */
export function occurrenceLabel(o: Occurrence, tz: string, text: CalendarText): string {
  const parts = [o.event.title, formatRange(o, tz, text)];
  if (o.event.location) parts.push(o.event.location);
  if (o.event.rrule) parts.push(text.t('cal.repeats'));
  if (o.event.myResponse === 'TENTATIVE') parts.push(text.t('cal.tentative'));
  return parts.join(', ');
}

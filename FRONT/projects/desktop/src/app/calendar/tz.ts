// Time zone arithmetic on IANA zones (TZID) with the platform's Intl database. No library:
// wall-clock values are plain strings ("YYYY-MM-DD", "YYYY-MM-DDTHH:mm"), instants are Dates.

export interface WallTime {
  readonly year: number;
  /** 1..12 */
  readonly month: number;
  readonly day: number;
  readonly hour: number;
  readonly minute: number;
}

const formatters = new Map<string, Intl.DateTimeFormat>();

function formatter(tz: string): Intl.DateTimeFormat {
  let f = formatters.get(tz);
  if (!f) {
    f = new Intl.DateTimeFormat('en-US', {
      timeZone: tz,
      hourCycle: 'h23',
      year: 'numeric',
      month: '2-digit',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
    });
    formatters.set(tz, f);
  }
  return f;
}

/** True for time zones the platform knows (IANA names such as "Europe/Madrid", or "UTC"). */
export function isValidTimeZone(tz: string): boolean {
  if (!tz || tz.length > 64) return false;
  try {
    formatter(tz);
    return true;
  } catch {
    return false;
  }
}

export function systemTimeZone(): string {
  return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
}

/** Wall-clock time of an instant in a zone. */
export function wallTimeOf(instant: Date, tz: string): WallTime {
  const parts: Record<string, number> = {};
  for (const p of formatter(tz).formatToParts(instant)) {
    if (p.type !== 'literal') parts[p.type] = Number(p.value);
  }
  return { year: parts['year']!, month: parts['month']!, day: parts['day']!, hour: parts['hour']! % 24, minute: parts['minute']! };
}

/** UTC offset of a zone at an instant, in minutes (east positive). */
export function offsetMinutes(instant: Date, tz: string): number {
  const w = wallTimeOf(instant, tz);
  const asUtc = Date.UTC(w.year, w.month - 1, w.day, w.hour, w.minute);
  const truncated = Math.floor(instant.getTime() / 60_000) * 60_000;
  return Math.round((asUtc - truncated) / 60_000);
}

function sameWall(a: WallTime, b: WallTime): boolean {
  return a.year === b.year && a.month === b.month && a.day === b.day && a.hour === b.hour && a.minute === b.minute;
}

/**
 * The instant of a wall-clock time in a zone, following RFC 5545 (3.3.5): an ambiguous time
 * (clocks going back) is the first occurrence; a time in a gap (clocks going forward) is read
 * with the offset before the gap, so it lands after the gap.
 */
export function instantOf(wall: WallTime, tz: string): Date {
  const naive = Date.UTC(wall.year, wall.month - 1, wall.day, wall.hour, wall.minute);
  const before = offsetMinutes(new Date(naive - 86_400_000), tz);
  const after = offsetMinutes(new Date(naive + 86_400_000), tz);
  const candidates = [...new Set([before, after])].map((o) => naive - o * 60_000);
  const valid = candidates.filter((t) => sameWall(wallTimeOf(new Date(t), tz), wall)).sort((a, b) => a - b);
  return new Date(valid.length ? valid[0]! : naive - before * 60_000);
}

// ---------- Wall-clock strings ----------

const pad = (n: number, width = 2) => String(n).padStart(width, '0');

export function formatLocalDate(w: Pick<WallTime, 'year' | 'month' | 'day'>): string {
  return `${pad(w.year, 4)}-${pad(w.month)}-${pad(w.day)}`;
}

export function formatLocal(w: WallTime): string {
  return `${formatLocalDate(w)}T${pad(w.hour)}:${pad(w.minute)}`;
}

const LOCAL = /^(\d{4})-(\d{2})-(\d{2})(?:T(\d{2}):(\d{2}))?$/;

/** Parses "YYYY-MM-DD" or "YYYY-MM-DDTHH:mm" (validated). */
export function parseLocal(value: string): WallTime {
  const m = LOCAL.exec(value);
  if (!m) throw new Error(`invalid local date-time: ${value}`);
  const w = { year: +m[1]!, month: +m[2]!, day: +m[3]!, hour: m[4] ? +m[4] : 0, minute: m[5] ? +m[5] : 0 };
  const check = new Date(Date.UTC(w.year, w.month - 1, w.day, w.hour, w.minute));
  if (
    check.getUTCFullYear() !== w.year ||
    check.getUTCMonth() !== w.month - 1 ||
    check.getUTCDate() !== w.day ||
    w.hour > 23 ||
    w.minute > 59
  ) {
    throw new Error(`invalid local date-time: ${value}`);
  }
  return w;
}

/** Calendar arithmetic on wall time (no zone involved). */
export function addMinutesLocal(w: WallTime, minutes: number): WallTime {
  const d = new Date(Date.UTC(w.year, w.month - 1, w.day, w.hour, w.minute) + minutes * 60_000);
  return { year: d.getUTCFullYear(), month: d.getUTCMonth() + 1, day: d.getUTCDate(), hour: d.getUTCHours(), minute: d.getUTCMinutes() };
}

export function addDaysLocal(w: WallTime, days: number): WallTime {
  const d = new Date(Date.UTC(w.year, w.month - 1, w.day + days, w.hour, w.minute));
  return { year: d.getUTCFullYear(), month: d.getUTCMonth() + 1, day: d.getUTCDate(), hour: d.getUTCHours(), minute: d.getUTCMinutes() };
}

/** Minutes between two wall times (b - a), ignoring zones. */
export function diffMinutesLocal(a: WallTime, b: WallTime): number {
  return (
    (Date.UTC(b.year, b.month - 1, b.day, b.hour, b.minute) - Date.UTC(a.year, a.month - 1, a.day, a.hour, a.minute)) /
    60_000
  );
}

/** 0 = Monday … 6 = Sunday. */
export function weekdayIndex(w: Pick<WallTime, 'year' | 'month' | 'day'>): number {
  return (new Date(Date.UTC(w.year, w.month - 1, w.day)).getUTCDay() + 6) % 7;
}

export function daysInMonth(year: number, month: number): number {
  return new Date(Date.UTC(year, month, 0)).getUTCDate();
}

/** "YYYY-MM-DD" of an instant in a zone. */
export function localDateOf(instant: Date, tz: string): string {
  return formatLocalDate(wallTimeOf(instant, tz));
}

/** Start of a local day in a zone, as an instant. */
export function startOfLocalDay(date: string, tz: string): Date {
  return instantOf(parseLocal(date), tz);
}

export function addDaysToDate(date: string, days: number): string {
  return formatLocalDate(addDaysLocal(parseLocal(date), days));
}

/** Locale for calendar labels. The UI is English for now; follow the UI language when localized. */
export const DATE_LOCALE = 'en-GB';

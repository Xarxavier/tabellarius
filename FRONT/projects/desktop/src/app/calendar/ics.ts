// Defensive parser for meeting invitations (iCalendar, RFC 5545; METHOD REQUEST, CANCEL or
// REPLY) found in mail. Mail is untrusted input: hard limits on size, line count, line length,
// nesting and text fields; only the properties below are read; nothing is executed or fetched;
// failures are values, not throws.
//
// Real invitations come from Outlook/Exchange (Windows zone names in TZID, a VTIMEZONE block,
// X-MICROSOFT-CDO-* fields), Google (UTC times) and Apple (custom TZIDs defined by a VTIMEZONE,
// folded lines); all of them are read.

import { parseRRule } from './recurrence';
import { Attendee, PartStat, RecurrenceRule } from './models';
import { addMinutesLocal, formatLocal, instantOf, isValidTimeZone, parseLocal, WallTime, wallTimeOf } from './tz';
import { WINDOWS_ZONES } from './windows-zones';

export const ICS_LIMITS = {
  maxBytes: 256 * 1024,
  maxLines: 5000,
  /** Unfolded line, for the properties that are parsed. */
  maxLineLength: 8 * 1024,
  /** Unfolded DESCRIPTION, kept up to this length; longer X-* lines are dropped (never read). */
  maxFreeTextLine: 64 * 1024,
  maxNesting: 4,
  maxEvents: 100,
  maxAttendees: 200,
  maxText: 2000,
  maxNotes: 10_000,
} as const;

export type InviteMethod = 'REQUEST' | 'CANCEL' | 'REPLY';

export interface Invite {
  /** REQUEST: an invitation to answer; CANCEL: the organizer cancelled it; REPLY: an attendee answered. */
  readonly method: InviteMethod;
  readonly uid: string;
  readonly sequence: number;
  readonly title: string;
  readonly allDay: boolean;
  /** Wall clock in `tzid` ("YYYY-MM-DDTHH:mm"); all-day: midnights, exclusive end. */
  readonly start: string;
  readonly end: string;
  /**
   * IANA zone (Windows names mapped through CLDR); "UTC" for UTC times and for zones defined only
   * by the invitation's VTIMEZONE (converted to UTC); `null` for all-day and floating times.
   */
  readonly tzid: string | null;
  readonly rrule: RecurrenceRule | null;
  readonly location: string;
  readonly notes: string;
  readonly organizer: Attendee | null;
  readonly attendees: readonly Attendee[];
}

/** Why an invitation could not be read (stable values; the UI shows a translation of each). */
export type InviteError =
  | 'not text'
  | 'too large'
  | 'too many lines'
  | 'line too long'
  | 'malformed line'
  | 'nesting too deep'
  | 'more than one event'
  | 'unbalanced components'
  | 'unterminated component'
  | 'not a meeting request'
  | 'no event'
  | 'missing or invalid UID'
  | 'missing or unsupported DTSTART'
  | 'unknown DTSTART time zone'
  | 'invalid DTSTART'
  | 'unsupported DTEND'
  | 'unknown DTEND time zone'
  | 'invalid DURATION'
  | 'end before start'
  | 'invalid DTEND'
  | 'unsupported RRULE'
  | 'unsupported VTIMEZONE'
  | 'too many attendees';

export type InviteResult = { readonly ok: true; readonly invite: Invite } | { readonly ok: false; readonly error: InviteError };

interface Property {
  readonly name: string;
  readonly params: ReadonlyMap<string, string>;
  readonly value: string;
}

interface Component {
  readonly name: string;
  readonly props: Property[];
  readonly children: Component[];
}

const fail = (error: InviteError): InviteResult => ({ ok: false, error });

class InviteFailure extends Error {
  constructor(readonly code: InviteError) {
    super(code);
  }
}

const METHODS: readonly InviteMethod[] = ['REQUEST', 'CANCEL', 'REPLY'];

/** Removes control characters (keeps tab and newline) and caps the length. */
function cleanText(value: string, max: number): string {
  // eslint-disable-next-line no-control-regex
  return value.replace(/[\u0000-\u0008\u000B-\u001F\u007F​-‏‪-‮⁦-⁩]/g, '').slice(0, max).trim();
}

/** TEXT unescaping (RFC 5545 3.3.11). */
function unescapeText(value: string): string {
  return value.replace(/\\([\\;,nN])/g, (_, c: string) => (c === 'n' || c === 'N' ? '\n' : c));
}

function parseLine(line: string): Property | null {
  // name *(";" param) ":" value — the first ":" outside quotes ends the parameters.
  let inQuotes = false;
  let colon = -1;
  for (let i = 0; i < line.length; i++) {
    const c = line[i];
    if (c === '"') inQuotes = !inQuotes;
    else if (c === ':' && !inQuotes) {
      colon = i;
      break;
    }
  }
  if (colon <= 0) return null;
  const head = line.slice(0, colon);
  const value = line.slice(colon + 1);
  const segments = head.match(/(?:[^;"]|"[^"]*")+/g) ?? [];
  const name = (segments[0] ?? '').toUpperCase();
  if (!/^[A-Z0-9-]{1,64}$/.test(name)) return null;
  const params = new Map<string, string>();
  for (const segment of segments.slice(1)) {
    const eq = segment.indexOf('=');
    if (eq <= 0) continue;
    params.set(segment.slice(0, eq).toUpperCase(), segment.slice(eq + 1).replace(/^"|"$/g, ''));
  }
  return { name, params, value };
}

/** Name of a content line before parsing it (for the length policy). */
function lineName(line: string): string {
  return (/^[A-Za-z0-9-]{1,64}/.exec(line)?.[0] ?? '').toUpperCase();
}

/** Unfolds (CRLF or LF followed by a space or tab continues a line) and applies the length policy. */
function unfold(text: string): string[] | InviteError {
  const rawLines = text.replace(/\r\n/g, '\n').replace(/\r/g, '\n').split('\n');
  if (rawLines.length > ICS_LIMITS.maxLines) return 'too many lines';
  const lines: string[] = [];
  for (const raw of rawLines) {
    if ((raw.startsWith(' ') || raw.startsWith('\t')) && lines.length) lines[lines.length - 1] += raw.slice(1);
    else if (raw.length) lines.push(raw);
  }
  const kept: string[] = [];
  for (const line of lines) {
    if (line.length <= ICS_LIMITS.maxLineLength) {
      kept.push(line);
      continue;
    }
    const name = lineName(line);
    if (name.startsWith('X-')) continue; // never read
    if (name === 'DESCRIPTION') kept.push(line.slice(0, ICS_LIMITS.maxFreeTextLine));
    else return 'line too long';
  }
  return kept;
}

/** The component tree (VCALENDAR > VEVENT/VTIMEZONE > …). */
function components(lines: readonly string[]): Component[] | InviteError {
  const roots: Component[] = [];
  const stack: Component[] = [];
  for (const line of lines) {
    const prop = parseLine(line);
    if (!prop) return 'malformed line';
    if (prop.name === 'BEGIN') {
      const component: Component = { name: prop.value.trim().toUpperCase(), props: [], children: [] };
      (stack.length ? stack[stack.length - 1]!.children : roots).push(component);
      stack.push(component);
      if (stack.length > ICS_LIMITS.maxNesting) return 'nesting too deep';
      continue;
    }
    if (prop.name === 'END') {
      const component = stack.pop();
      if (!component || component.name !== prop.value.trim().toUpperCase()) return 'unbalanced components';
      continue;
    }
    stack[stack.length - 1]?.props.push(prop);
  }
  if (stack.length) return 'unterminated component';
  return roots;
}

const get = (c: Component, name: string) => c.props.find((p) => p.name === name);

// ---------- Time zones ----------

/** A VTIMEZONE observance (STANDARD or DAYLIGHT). */
interface Observance {
  /** Local onset in the offset before it (`from`). */
  readonly start: WallTime;
  /** Minutes east of UTC. */
  readonly from: number;
  readonly to: number;
  /** Yearly rule: month (1..12) and the day in it. */
  readonly rule: { readonly month: number; readonly day: (year: number) => number; readonly until: number | null } | null;
  readonly rdates: readonly WallTime[];
}

type Zone = { readonly kind: 'iana'; readonly tz: string } | { readonly kind: 'rules'; readonly observances: readonly Observance[] };

const WEEKDAY_CODES = ['SU', 'MO', 'TU', 'WE', 'TH', 'FR', 'SA'];

const windowsLower = new Map(Object.entries(WINDOWS_ZONES).map(([k, v]) => [k.toLowerCase(), v]));

/** An IANA name the platform knows, in its canonical spelling. */
function ianaZone(name: string): string | null {
  if (!/^[A-Za-z][A-Za-z0-9_+-]*(?:\/[A-Za-z0-9_+-]+){0,2}$/.test(name) || !isValidTimeZone(name)) return null;
  try {
    return new Intl.DateTimeFormat('en-US', { timeZone: name }).resolvedOptions().timeZone;
  } catch {
    return null;
  }
}

/** A TZID that names a zone by itself: UTC, a Windows zone name or an IANA name (also with a vendor prefix). */
function namedZone(tzid: string): string | null {
  const name = tzid.trim();
  if (/^(?:UTC|GMT|Z|Etc\/UTC|Etc\/GMT|Coordinated Universal Time)$/i.test(name)) return 'UTC';
  const windows = WINDOWS_ZONES[name] ?? windowsLower.get(name.toLowerCase());
  if (windows) return ianaZone(windows) ?? windows;
  const direct = ianaZone(name);
  if (direct) return direct;
  // "/mozilla.org/20050126_1/Europe/Madrid", "/example.com/Olson_2001/America/New_York"
  const segments = name.split('/').filter(Boolean);
  for (const count of [3, 2]) {
    if (segments.length > count) {
      const tail = ianaZone(segments.slice(-count).join('/'));
      if (tail) return tail;
    }
  }
  return null;
}

function parseOffset(value: string | undefined): number | null {
  const m = /^([+-])(\d{2})(\d{2})(\d{2})?$/.exec((value ?? '').trim());
  if (!m) return null;
  const minutes = +m[2]! * 60 + +m[3]!;
  return minutes > 18 * 60 ? null : (m[1] === '-' ? -1 : 1) * minutes;
}

function parseWall(value: string): WallTime | null {
  const m = /^(\d{4})(\d{2})(\d{2})T(\d{2})(\d{2})(\d{2})?$/.exec(value.trim());
  if (!m) return null;
  return { year: +m[1]!, month: +m[2]!, day: +m[3]!, hour: +m[4]!, minute: +m[5]! };
}

/** Day of `month` in `year` chosen by BYDAY (e.g. "-1SU", "2MO") and/or BYMONTHDAY. */
function ruleDay(byDay: string | undefined, byMonthDay: string | undefined, month: number): ((year: number) => number) | null {
  const monthDays = byMonthDay ? byMonthDay.split(',').map(Number) : null;
  if (monthDays && !monthDays.every((d) => Number.isInteger(d) && d >= 1 && d <= 31)) return null;
  if (!byDay) return monthDays ? () => monthDays[0]! : null;
  const m = /^([+-]?\d)?(SU|MO|TU|WE|TH|FR|SA)$/.exec(byDay.trim());
  if (!m) return null;
  const weekday = WEEKDAY_CODES.indexOf(m[2]!);
  const nth = m[1] ? Number(m[1]) : 0;
  if (nth === 0 && !monthDays) return null;
  return (year) => {
    const last = new Date(Date.UTC(year, month, 0)).getUTCDate();
    const days = Array.from({ length: last }, (_, i) => i + 1).filter((d) => new Date(Date.UTC(year, month - 1, d)).getUTCDay() === weekday);
    if (monthDays) return days.find((d) => monthDays.includes(d)) ?? days[0]!;
    return (nth > 0 ? days[nth - 1] : days[days.length + nth]) ?? days[days.length - 1]!;
  };
}

function parseObservance(c: Component): Observance | null {
  const start = parseWall(get(c, 'DTSTART')?.value ?? '');
  const from = parseOffset(get(c, 'TZOFFSETFROM')?.value);
  const to = parseOffset(get(c, 'TZOFFSETTO')?.value);
  if (!start || from === null || to === null) return null;
  const rdates: WallTime[] = [];
  for (const p of c.props.filter((p) => p.name === 'RDATE')) {
    for (const v of p.value.split(',')) {
      const w = parseWall(v);
      if (!w) return null;
      rdates.push(w);
    }
  }
  const rruleProp = get(c, 'RRULE');
  if (!rruleProp) return { start, from, to, rule: null, rdates };
  const parts = new Map(
    rruleProp.value
      .split(';')
      .filter(Boolean)
      .map((p) => {
        const [k, v = ''] = p.split('=');
        return [k!.toUpperCase(), v.toUpperCase()] as const;
      }),
  );
  if (parts.get('FREQ') !== 'YEARLY' || (parts.get('INTERVAL') ?? '1') !== '1') return null;
  const month = Number(parts.get('BYMONTH') ?? start.month);
  if (!Number.isInteger(month) || month < 1 || month > 12) return null;
  const day = parts.has('BYDAY') || parts.has('BYMONTHDAY') ? ruleDay(parts.get('BYDAY'), parts.get('BYMONTHDAY'), month) : () => start.day;
  if (!day) return null;
  let until: number | null = null;
  if (parts.has('UNTIL')) {
    const m = /^(\d{4})(\d{2})(\d{2})(?:T(\d{2})(\d{2})(\d{2})Z?)?$/.exec(parts.get('UNTIL')!);
    if (!m) return null;
    until = Date.UTC(+m[1]!, +m[2]! - 1, +m[3]!, +(m[4] ?? 23), +(m[5] ?? 59), +(m[6] ?? 59));
  }
  for (const key of parts.keys()) {
    if (!['FREQ', 'INTERVAL', 'BYMONTH', 'BYDAY', 'BYMONTHDAY', 'UNTIL', 'COUNT', 'WKST'].includes(key)) return null;
  }
  return { start, from, to, rule: { month, day, until }, rdates };
}

const utcOf = (w: WallTime, offset: number) => Date.UTC(w.year, w.month - 1, w.day, w.hour, w.minute) - offset * 60_000;

/** The latest onset (UTC ms) of an observance at or before `t`, or null. */
function latestOnset(o: Observance, t: number): number | null {
  const candidates = [utcOf(o.start, o.from), ...o.rdates.map((w) => utcOf(w, o.from))];
  if (o.rule) {
    const year = new Date(t).getUTCFullYear();
    for (let y = Math.max(o.start.year, year - 1); y <= year + 1; y++) {
      const onset = utcOf({ year: y, month: o.rule.month, day: o.rule.day(y), hour: o.start.hour, minute: o.start.minute }, o.from);
      if (onset >= candidates[0]! && (o.rule.until === null || onset <= o.rule.until)) candidates.push(onset);
    }
  }
  const before = candidates.filter((c) => c <= t);
  return before.length ? Math.max(...before) : null;
}

/** UTC offset (minutes) the observances give at instant `t`. */
function offsetAt(observances: readonly Observance[], t: number): number {
  let best: { onset: number; to: number } | null = null;
  for (const o of observances) {
    const onset = latestOnset(o, t);
    if (onset !== null && (!best || onset > best.onset)) best = { onset, to: o.to };
  }
  if (best) return best.to;
  // Before every onset: the offset in force before the earliest one.
  const earliest = [...observances].sort((a, b) => utcOf(a.start, a.from) - utcOf(b.start, b.from))[0]!;
  return earliest.from;
}

/** Instant of a wall time under VTIMEZONE rules, with RFC 5545 3.3.5 gap/overlap handling. */
function instantByRules(wall: WallTime, observances: readonly Observance[]): Date {
  const naive = Date.UTC(wall.year, wall.month - 1, wall.day, wall.hour, wall.minute);
  const offsets = [...new Set(observances.flatMap((o) => [o.from, o.to]))];
  const valid = offsets.map((o) => naive - o * 60_000).filter((t) => offsetAt(observances, t) * 60_000 === naive - t);
  if (valid.length) return new Date(Math.min(...valid));
  return new Date(naive - offsetAt(observances, naive - 86_400_000) * 60_000);
}

/** TZID → zone: a name the platform maps (preferred) or the invitation's own VTIMEZONE rules. */
function resolveZone(tzid: string, timezones: ReadonlyMap<string, Component>): Zone | 'unknown' | 'unsupported' {
  const named = namedZone(tzid);
  if (named) return { kind: 'iana', tz: named };
  const vtimezone = timezones.get(tzid.trim());
  if (!vtimezone) return 'unknown';
  const location = get(vtimezone, 'X-LIC-LOCATION')?.value;
  const located = location ? namedZone(location) : null;
  if (located) return { kind: 'iana', tz: located };
  const observances = vtimezone.children.filter((c) => c.name === 'STANDARD' || c.name === 'DAYLIGHT').map(parseObservance);
  if (!observances.length || observances.some((o) => !o)) return 'unsupported';
  return { kind: 'rules', observances: observances as Observance[] };
}

// ---------- Dates ----------

/** A DTSTART/DTEND value: a date, a wall clock in an IANA zone, a floating wall clock, or an instant. */
type Moment =
  | { readonly kind: 'date'; readonly local: string }
  | { readonly kind: 'zoned'; readonly local: string; readonly tz: string }
  | { readonly kind: 'floating'; readonly local: string }
  | { readonly kind: 'instant'; readonly instant: Date };

function parseMoment(prop: Property, timezones: ReadonlyMap<string, Component>, which: 'DTSTART' | 'DTEND'): Moment {
  const value = prop.value.trim();
  const unsupported = which === 'DTSTART' ? 'missing or unsupported DTSTART' : 'unsupported DTEND';
  const invalid = which === 'DTSTART' ? 'invalid DTSTART' : 'invalid DTEND';
  const check = (local: string) => {
    try {
      parseLocal(local);
    } catch {
      throw new InviteFailure(invalid);
    }
    return local;
  };
  if ((prop.params.get('VALUE') ?? '').toUpperCase() === 'DATE' || /^\d{8}$/.test(value)) {
    const m = /^(\d{4})(\d{2})(\d{2})$/.exec(value);
    if (!m) throw new InviteFailure(unsupported);
    return { kind: 'date', local: check(`${m[1]}-${m[2]}-${m[3]}T00:00`) };
  }
  const m = /^(\d{4})(\d{2})(\d{2})T(\d{2})(\d{2})(\d{2})?(Z?)$/.exec(value);
  if (!m) throw new InviteFailure(unsupported);
  const local = check(`${m[1]}-${m[2]}-${m[3]}T${m[4]}:${m[5]}`);
  if (m[7]) return { kind: 'zoned', local, tz: 'UTC' };
  const tzid = prop.params.get('TZID');
  if (tzid === undefined) return { kind: 'floating', local };
  if (tzid.length > 128) throw new InviteFailure(which === 'DTSTART' ? 'unknown DTSTART time zone' : 'unknown DTEND time zone');
  const zone = resolveZone(tzid, timezones);
  if (zone === 'unknown') throw new InviteFailure(which === 'DTSTART' ? 'unknown DTSTART time zone' : 'unknown DTEND time zone');
  if (zone === 'unsupported') throw new InviteFailure('unsupported VTIMEZONE');
  if (zone.kind === 'iana') return { kind: 'zoned', local, tz: zone.tz };
  return { kind: 'instant', instant: instantByRules(parseLocal(local), zone.observances) };
}

/** DURATION (e.g. PT1H30M, P1D) in minutes. */
function parseDuration(value: string): number | null {
  const m = /^\+?P(?:(\d+)W)?(?:(\d+)D)?(?:T(?:(\d+)H)?(?:(\d+)M)?(?:(\d+)S)?)?$/.exec(value.trim());
  if (!m) return null;
  const [, w = '0', d = '0', h = '0', mi = '0'] = m;
  return ((+w * 7 + +d) * 24 + +h) * 60 + +mi;
}

function parseAddress(prop: Property): Attendee | null {
  const email = prop.value.replace(/^mailto:/i, '').trim();
  if (!/^[^\s@<>"]{1,64}@[^\s@<>"]{1,255}$/.test(email)) return null;
  const partstat = (prop.params.get('PARTSTAT') ?? 'NEEDS-ACTION').toUpperCase();
  const name = prop.params.get('CN');
  return {
    email: cleanText(email, 320),
    name: name ? cleanText(name, 200) : undefined,
    partstat: (['ACCEPTED', 'TENTATIVE', 'DECLINED'].includes(partstat) ? partstat : 'NEEDS-ACTION') as PartStat,
  };
}

/** Start and end as wall clocks in one zone (see `Invite.tzid`). */
function times(
  event: Component,
  timezones: ReadonlyMap<string, Component>,
): { start: string; end: string; tzid: string | null; allDay: boolean } {
  const dtstart = get(event, 'DTSTART');
  if (!dtstart) throw new InviteFailure('missing or unsupported DTSTART');
  const start = parseMoment(dtstart, timezones, 'DTSTART');
  const dtend = get(event, 'DTEND');
  const end = dtend ? parseMoment(dtend, timezones, 'DTEND') : null;

  // Wall clock of the start in its zone; VTIMEZONE-only zones are expressed in UTC.
  const tzid = start.kind === 'zoned' ? start.tz : start.kind === 'instant' ? 'UTC' : null;
  const startLocal = start.kind === 'instant' ? formatLocal(wallTimeOf(start.instant, 'UTC')) : start.local;
  let endLocal: string;
  if (end) {
    if (start.kind === 'date' || start.kind === 'floating') {
      if (end.kind !== start.kind) throw new InviteFailure('unsupported DTEND');
      endLocal = end.local;
    } else if (end.kind === 'zoned' && end.tz === tzid) {
      endLocal = end.local;
    } else if (end.kind === 'zoned' || end.kind === 'instant') {
      // Another zone: the same instant on the start's wall clock.
      const instant = end.kind === 'instant' ? end.instant : instantOf(parseLocal(end.local), end.tz);
      endLocal = formatLocal(wallTimeOf(instant, tzid!));
    } else {
      throw new InviteFailure('unsupported DTEND');
    }
  } else {
    const duration = get(event, 'DURATION');
    const minutes = duration ? parseDuration(duration.value) : start.kind === 'date' ? 1440 : 0;
    if (minutes === null) throw new InviteFailure('invalid DURATION');
    endLocal = formatLocal(addMinutesLocal(parseLocal(startLocal), minutes));
  }
  if (endLocal < startLocal) throw new InviteFailure('end before start');

  // Outlook marks all-day events made in a zone with midnights and X-MICROSOFT-CDO-ALLDAYEVENT.
  const outlookAllDay =
    (get(event, 'X-MICROSOFT-CDO-ALLDAYEVENT')?.value.trim().toUpperCase() === 'TRUE' ||
      get(event, 'X-MICROSOFT-MSNCALENDAR-ALLDAYEVENT')?.value.trim().toUpperCase() === 'TRUE') &&
    start.kind === 'zoned' &&
    start.local.endsWith('T00:00') &&
    endLocal.endsWith('T00:00') &&
    endLocal > startLocal;
  if (outlookAllDay) return { start: startLocal, end: endLocal, tzid: null, allDay: true };
  return { start: startLocal, end: endLocal, tzid, allDay: start.kind === 'date' };
}

/** Parses a text/calendar part. Returns an error value for anything unexpected. */
export function parseInvite(text: string): InviteResult {
  if (typeof text !== 'string') return fail('not text');
  if (new TextEncoder().encode(text).length > ICS_LIMITS.maxBytes) return fail('too large');

  const lines = unfold(text);
  if (typeof lines === 'string') return fail(lines);
  const roots = components(lines);
  if (typeof roots === 'string') return fail(roots);

  const calendar = roots.find((c) => c.name === 'VCALENDAR');
  const method = (calendar && get(calendar, 'METHOD')?.value.trim().toUpperCase()) as InviteMethod | undefined;
  if (!method || !METHODS.includes(method)) return fail('not a meeting request');

  // One event: the master and, for a series, its moved or changed occurrences (RECURRENCE-ID).
  const events = calendar!.children.filter((c) => c.name === 'VEVENT');
  if (!events.length) return fail('no event');
  if (events.length > ICS_LIMITS.maxEvents) return fail('more than one event');
  const masters = events.filter((e) => !get(e, 'RECURRENCE-ID'));
  if (masters.length > 1) return fail('more than one event');
  const event = masters[0] ?? events[0]!;

  const uid = get(event, 'UID')?.value.trim() ?? '';
  if (!uid || uid.length > 255 || !/^[\x21-\x7e]+$/.test(uid)) return fail('missing or invalid UID');
  if (events.some((e) => get(e, 'UID')?.value.trim() !== uid)) return fail('more than one event');

  const timezones = new Map<string, Component>();
  for (const tz of calendar!.children.filter((c) => c.name === 'VTIMEZONE')) {
    const id = get(tz, 'TZID')?.value.trim();
    if (id && !timezones.has(id)) timezones.set(id, tz);
  }

  let when: ReturnType<typeof times>;
  try {
    when = times(event, timezones);
  } catch (e) {
    if (e instanceof InviteFailure) return fail(e.code);
    throw e;
  }

  let rrule: RecurrenceRule | null = null;
  const rruleProp = masters.length ? get(event, 'RRULE') : undefined;
  if (rruleProp) {
    try {
      rrule = parseRRule(rruleProp.value);
    } catch {
      return fail('unsupported RRULE');
    }
  }

  const attendeeProps = event.props.filter((p) => p.name === 'ATTENDEE');
  if (attendeeProps.length > ICS_LIMITS.maxAttendees) return fail('too many attendees');
  const sequence = Number(get(event, 'SEQUENCE')?.value ?? '0');
  const organizer = get(event, 'ORGANIZER');

  return {
    ok: true,
    invite: {
      method,
      uid,
      sequence: Number.isInteger(sequence) && sequence >= 0 ? sequence : 0,
      title: cleanText(unescapeText(get(event, 'SUMMARY')?.value ?? ''), ICS_LIMITS.maxText) || '(no title)',
      allDay: when.allDay,
      start: when.start,
      end: when.end,
      tzid: when.tzid,
      rrule,
      location: cleanText(unescapeText(get(event, 'LOCATION')?.value ?? ''), ICS_LIMITS.maxText),
      notes: cleanText(unescapeText(get(event, 'DESCRIPTION')?.value ?? ''), ICS_LIMITS.maxNotes),
      organizer: organizer ? parseAddress(organizer) : null,
      attendees: attendeeProps.map(parseAddress).filter((a): a is Attendee => !!a),
    },
  };
}

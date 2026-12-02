// Defensive parser for meeting invitations (iCalendar, RFC 5545, METHOD:REQUEST) found in mail.
// Mail is untrusted input: hard limits on size, line count, line length and text fields; only
// the properties below are read; nothing is executed or fetched; failures are values, not throws.

import { parseRRule } from './recurrence';
import { Attendee, PartStat, RecurrenceRule } from './models';
import { addMinutesLocal, formatLocal, isValidTimeZone, parseLocal } from './tz';

export const ICS_LIMITS = {
  maxBytes: 256 * 1024,
  maxLines: 5000,
  maxLineLength: 8 * 1024,
  maxAttendees: 200,
  maxText: 2000,
  maxNotes: 10_000,
} as const;

export interface Invite {
  readonly method: 'REQUEST';
  readonly uid: string;
  readonly sequence: number;
  readonly title: string;
  readonly allDay: boolean;
  /** Wall clock in `tzid` ("YYYY-MM-DDTHH:mm"); all-day: midnights, exclusive end. */
  readonly start: string;
  readonly end: string;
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
  | 'invalid DTSTART'
  | 'unsupported DTEND'
  | 'invalid DURATION'
  | 'end before start'
  | 'invalid DTEND'
  | 'unsupported RRULE'
  | 'too many attendees';

export type InviteResult = { readonly ok: true; readonly invite: Invite } | { readonly ok: false; readonly error: InviteError };

interface Property {
  readonly name: string;
  readonly params: ReadonlyMap<string, string>;
  readonly value: string;
}

const fail = (error: InviteError): InviteResult => ({ ok: false, error });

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

/** DTSTART/DTEND value → wall clock + zone. */
function parseDateTime(prop: Property): { local: string; tzid: string | null; allDay: boolean } | null {
  const value = prop.value.trim();
  if (prop.params.get('VALUE') === 'DATE' || /^\d{8}$/.test(value)) {
    const m = /^(\d{4})(\d{2})(\d{2})$/.exec(value);
    if (!m) return null;
    return { local: `${m[1]}-${m[2]}-${m[3]}T00:00`, tzid: null, allDay: true };
  }
  const m = /^(\d{4})(\d{2})(\d{2})T(\d{2})(\d{2})(\d{2})(Z?)$/.exec(value);
  if (!m) return null;
  const local = `${m[1]}-${m[2]}-${m[3]}T${m[4]}:${m[5]}`;
  const tzid = m[7] ? 'UTC' : (prop.params.get('TZID') ?? null);
  if (tzid === null) return null; // floating timed events are ambiguous: refuse
  if (!isValidTimeZone(tzid)) return null;
  return { local, tzid, allDay: false };
}

/** DURATION (e.g. PT1H30M, P1D) in minutes. */
function parseDuration(value: string): number | null {
  const m = /^P(?:(\d+)W)?(?:(\d+)D)?(?:T(?:(\d+)H)?(?:(\d+)M)?(?:(\d+)S)?)?$/.exec(value.trim());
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

/** Parses a text/calendar part. Returns an error value for anything unexpected. */
export function parseInvite(text: string): InviteResult {
  if (typeof text !== 'string') return fail('not text');
  if (new TextEncoder().encode(text).length > ICS_LIMITS.maxBytes) return fail('too large');

  // Unfold (CRLF or LF followed by a space or tab continues the previous line).
  const rawLines = text.replace(/\r\n/g, '\n').replace(/\r/g, '\n').split('\n');
  if (rawLines.length > ICS_LIMITS.maxLines) return fail('too many lines');
  const lines: string[] = [];
  for (const raw of rawLines) {
    if ((raw.startsWith(' ') || raw.startsWith('\t')) && lines.length) lines[lines.length - 1] += raw.slice(1);
    else if (raw.length) lines.push(raw);
    if (lines.length && lines[lines.length - 1]!.length > ICS_LIMITS.maxLineLength) return fail('line too long');
  }

  const stack: string[] = [];
  let method: string | null = null;
  let events = 0;
  let event: Property[] | null = null;
  let collected: Property[] | null = null;
  for (const line of lines) {
    const prop = parseLine(line);
    if (!prop) return fail('malformed line');
    if (prop.name === 'BEGIN') {
      const component = prop.value.trim().toUpperCase();
      stack.push(component);
      if (stack.length > 4) return fail('nesting too deep');
      if (component === 'VEVENT' && stack.length === 2 && stack[0] === 'VCALENDAR') {
        if (++events > 1) return fail('more than one event');
        event = [];
      }
      continue;
    }
    if (prop.name === 'END') {
      const component = stack.pop();
      if (component !== prop.value.trim().toUpperCase()) return fail('unbalanced components');
      if (component === 'VEVENT' && event) {
        collected = event;
        event = null;
      }
      continue;
    }
    if (stack.length === 1 && prop.name === 'METHOD') method = prop.value.trim().toUpperCase();
    // Only the event's own properties; nested VALARMs and VTIMEZONEs are ignored.
    else if (event && stack.length === 2) event.push(prop);
  }
  if (stack.length) return fail('unterminated component');
  if (method !== 'REQUEST') return fail('not a meeting request');
  if (!collected) return fail('no event');

  const get = (name: string) => collected!.find((p) => p.name === name);
  const uid = get('UID')?.value.trim() ?? '';
  if (!uid || uid.length > 255 || !/^[\x21-\x7e]+$/.test(uid)) return fail('missing or invalid UID');

  const dtstartProp = get('DTSTART');
  const start = dtstartProp ? parseDateTime(dtstartProp) : null;
  if (!start) return fail('missing or unsupported DTSTART');
  try {
    parseLocal(start.local);
  } catch {
    return fail('invalid DTSTART');
  }

  let end: string;
  const dtendProp = get('DTEND');
  const durationProp = get('DURATION');
  if (dtendProp) {
    const parsed = parseDateTime(dtendProp);
    if (!parsed || parsed.allDay !== start.allDay || (!start.allDay && parsed.tzid !== start.tzid)) {
      return fail('unsupported DTEND');
    }
    end = parsed.local;
  } else {
    const minutes = durationProp ? parseDuration(durationProp.value) : start.allDay ? 1440 : 0;
    if (minutes === null) return fail('invalid DURATION');
    end = formatLocal(addMinutesLocal(parseLocal(start.local), minutes));
  }
  try {
    parseLocal(end);
    if (end < start.local) return fail('end before start');
  } catch {
    return fail('invalid DTEND');
  }

  let rrule: RecurrenceRule | null = null;
  const rruleProp = get('RRULE');
  if (rruleProp) {
    try {
      rrule = parseRRule(rruleProp.value);
    } catch {
      return fail('unsupported RRULE');
    }
  }

  const attendeeProps = collected.filter((p) => p.name === 'ATTENDEE');
  if (attendeeProps.length > ICS_LIMITS.maxAttendees) return fail('too many attendees');
  const sequence = Number(get('SEQUENCE')?.value ?? '0');

  return {
    ok: true,
    invite: {
      method: 'REQUEST',
      uid,
      sequence: Number.isInteger(sequence) && sequence >= 0 ? sequence : 0,
      title: cleanText(unescapeText(get('SUMMARY')?.value ?? ''), ICS_LIMITS.maxText) || '(no title)',
      allDay: start.allDay,
      start: start.local,
      end,
      tzid: start.tzid,
      rrule,
      location: cleanText(unescapeText(get('LOCATION')?.value ?? ''), ICS_LIMITS.maxText),
      notes: cleanText(unescapeText(get('DESCRIPTION')?.value ?? ''), ICS_LIMITS.maxNotes),
      organizer: get('ORGANIZER') ? parseAddress(get('ORGANIZER')!) : null,
      attendees: attendeeProps.map(parseAddress).filter((a): a is Attendee => !!a),
    },
  };
}

import { Message } from '../models';

/** One address in a To/Cc/Bcc field. */
export interface Recipient {
  /** Display name, possibly empty. */
  readonly name: string;
  readonly email: string;
  /** The address looks deliverable (checked again by the engine). */
  readonly valid: boolean;
}

/** A known address offered while typing, with how often it was seen. */
export interface KnownAddress {
  readonly name: string;
  readonly email: string;
  readonly count: number;
}

const ADDRESS = /^[^\s@<>()[\]\\,;:"]+@[^\s@<>()[\]\\,;:"]+\.[^\s@<>()[\]\\,;:"]{2,}$/;

export function isValidAddress(email: string): boolean {
  return email.length <= 254 && ADDRESS.test(email);
}

/** Splits on commas and semicolons outside quotes and angle brackets. */
function split(field: string): string[] {
  const parts: string[] = [];
  let current = '';
  let quoted = false;
  let angle = false;
  for (const c of field) {
    if (c === '"' && !angle) quoted = !quoted;
    else if (c === '<' && !quoted) angle = true;
    else if (c === '>' && !quoted) angle = false;
    if ((c === ',' || c === ';') && !quoted && !angle) {
      parts.push(current);
      current = '';
    } else {
      current += c;
    }
  }
  parts.push(current);
  return parts.map((p) => p.trim()).filter(Boolean);
}

/** Parses one entry: `a@example.com`, `Name <a@example.com>` or `"Last, First" <a@example.com>`. */
export function parseRecipient(entry: string): Recipient {
  const text = entry.trim();
  const angle = /^(.*?)<([^<>]*)>\s*$/.exec(text);
  if (angle) {
    const name = angle[1]
      .trim()
      .replace(/^"(.*)"$/, '$1')
      .replace(/\\"/g, '"')
      .trim();
    const email = angle[2].trim();
    return { name, email, valid: isValidAddress(email) };
  }
  const email = text.replace(/^mailto:/i, '');
  return { name: '', email, valid: isValidAddress(email) };
}

/** Parses a field, dropping exact duplicates (same address, case-insensitive). */
export function parseRecipients(field: string): Recipient[] {
  const seen = new Set<string>();
  const out: Recipient[] = [];
  for (const part of split(field)) {
    const r = parseRecipient(part);
    const key = r.email.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(r);
  }
  return out;
}

/** One recipient as the engine reads it (quotes the name when it needs them). */
export function formatRecipient(r: Recipient): string {
  if (!r.name) return r.email;
  const name = /[,;<>"@()]/.test(r.name) ? `"${r.name.replace(/"/g, '\\"')}"` : r.name;
  return `${name} <${r.email}>`;
}

export function formatRecipients(list: readonly Recipient[]): string {
  return list.map(formatRecipient).join(', ');
}

/**
 * Addresses known from mail already on this PC (senders and recipients), most frequent first.
 * Nothing is looked up anywhere else.
 */
export function knownAddresses(
  messages: readonly Message[],
  ownAddresses: readonly string[] = [],
): KnownAddress[] {
  const own = new Set(ownAddresses.map((a) => a.toLowerCase()));
  const byEmail = new Map<string, { name: string; email: string; count: number }>();
  const add = (name: string, email: string) => {
    const key = email.toLowerCase();
    if (!isValidAddress(email) || own.has(key)) return;
    const known = byEmail.get(key);
    if (known) {
      known.count++;
      if (!known.name && name) known.name = name;
    } else {
      byEmail.set(key, { name, email, count: 1 });
    }
  };
  for (const m of messages) {
    add(m.from.name, m.from.email);
    for (const field of [m.to, m.cc]) {
      if (!field || field === '(no recipient)') continue;
      for (const r of parseRecipients(field)) add(r.name, r.email);
    }
  }
  return [...byEmail.values()].sort((a, b) => b.count - a.count || a.email.localeCompare(b.email));
}

/** Known addresses whose name or address has a word starting with `query`, best first. */
export function suggest(
  known: readonly KnownAddress[],
  query: string,
  exclude: readonly Recipient[] = [],
  limit = 6,
): KnownAddress[] {
  const q = query.trim().toLowerCase();
  if (!q) return [];
  const taken = new Set(exclude.map((r) => r.email.toLowerCase()));
  const matches = (text: string) =>
    text
      .toLowerCase()
      .split(/[\s.@_-]+/)
      .some((w) => w.startsWith(q)) || text.toLowerCase().startsWith(q);
  return known
    .filter((k) => !taken.has(k.email.toLowerCase()) && (matches(k.name) || matches(k.email)))
    .slice(0, limit);
}

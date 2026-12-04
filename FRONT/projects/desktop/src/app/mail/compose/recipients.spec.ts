import { createMessage } from '../../testing/mock-data';
import { Message } from '../models';
import {
  formatRecipient,
  formatRecipients,
  isValidAddress,
  knownAddresses,
  parseRecipient,
  parseRecipients,
  suggest,
} from './recipients';

function demoMessage(seed: Partial<Message>): Message {
  return createMessage({
    accountId: 'acc',
    subject: 's',
    date: new Date(0),
    from: { name: '', email: '' },
    ...seed,
  });
}

describe('recipients', () => {
  it('parses plain, named and quoted addresses', () => {
    expect(
      parseRecipients('a@example.com; Ana <ana@example.org>, "Doe, Jo" <jo@example.net>'),
    ).toEqual([
      { name: '', email: 'a@example.com', valid: true },
      { name: 'Ana', email: 'ana@example.org', valid: true },
      { name: 'Doe, Jo', email: 'jo@example.net', valid: true },
    ]);
  });

  it('flags invalid entries and drops duplicates', () => {
    const list = parseRecipients(
      'not an address, a@example.com, A@example.com, b@localhost, mailto:c@example.org',
    );
    expect(list.map((r) => [r.email, r.valid])).toEqual([
      ['not an address', false],
      ['a@example.com', true],
      ['b@localhost', false],
      ['c@example.org', true],
    ]);
  });

  it('validates addresses', () => {
    expect(isValidAddress('ana.perez+news@sub.example.com')).toBe(true);
    for (const bad of [
      '',
      'a@',
      '@example.com',
      'a b@example.com',
      'a@example',
      'a@@example.com',
      'a@exa<mple.com',
    ]) {
      expect(isValidAddress(bad)).toBe(false);
    }
  });

  it('formats back, quoting names that need it', () => {
    expect(formatRecipient(parseRecipient('Ana <ana@example.org>'))).toBe('Ana <ana@example.org>');
    expect(formatRecipient({ name: 'Doe, Jo', email: 'jo@example.net', valid: true })).toBe(
      '"Doe, Jo" <jo@example.net>',
    );
    expect(formatRecipient({ name: 'Say "hi"', email: 'h@example.net', valid: true })).toBe(
      '"Say \\"hi\\"" <h@example.net>',
    );
    expect(formatRecipients(parseRecipients('a@example.com,  Ana <ana@example.org>'))).toBe(
      'a@example.com, Ana <ana@example.org>',
    );
  });

  it('learns addresses from local mail only, most frequent first, without your own', () => {
    const known = knownAddresses(
      [
        demoMessage({
          from: { name: 'Ana', email: 'ana@example.org' },
          to: 'you@example.com, bo@example.net',
        }),
        demoMessage({
          from: { name: 'Ana', email: 'ANA@example.org' },
          cc: '"Doe, Jo" <jo@example.net>',
        }),
        demoMessage({ from: { name: 'You', email: 'you@example.com' }, to: '(no recipient)' }),
      ],
      ['you@example.com'],
    );
    expect(known.map((k) => [k.email, k.count])).toEqual([
      ['ana@example.org', 2],
      ['bo@example.net', 1],
      ['jo@example.net', 1],
    ]);
    expect(suggest(known, 'do').map((k) => k.email)).toEqual(['jo@example.net']);
    expect(suggest(known, 'an').map((k) => k.email)).toEqual(['ana@example.org']);
    expect(suggest(known, 'example').length).toBe(3);
    expect(suggest(known, 'an', [{ name: '', email: 'ana@example.org', valid: true }])).toEqual([]);
    expect(suggest(known, '  ')).toEqual([]);
  });
});

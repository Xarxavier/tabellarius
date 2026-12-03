import {
  formatSize,
  inlineImageBytes,
  MAX_ATTACHMENTS,
  MAX_MESSAGE_BYTES,
  messageLimit,
  planAttach,
} from './attachments';

function file(name: string, size: number): File {
  const f = new File([], name);
  Object.defineProperty(f, 'size', { value: size });
  return f;
}

describe('attachment limits', () => {
  it('has a limit per account type, IMAP when unknown', () => {
    expect(messageLimit('imap')).toBe(25 * 1024 * 1024);
    expect(messageLimit('microsoft')).toBe(35 * 1024 * 1024);
    expect(messageLimit(undefined)).toBe(MAX_MESSAGE_BYTES.imap);
  });

  it('takes files in order while the total fits', () => {
    const mb = 1024 * 1024;
    const plan = planAttach(
      [file('a', 10 * mb), file('b', 20 * mb), file('c', 5 * mb)],
      8 * mb,
      1,
      25 * mb,
    );
    expect(plan.accepted.map((f) => f.name)).toEqual(['a', 'c']);
    expect(plan.refused.map((r) => [r.file.name, r.reason])).toEqual([['b', 'tooLarge']]);
  });

  it('refuses files beyond the count limit', () => {
    const plan = planAttach([file('a', 1), file('b', 1)], 0, MAX_ATTACHMENTS - 1, 100);
    expect(plan.accepted.map((f) => f.name)).toEqual(['a']);
    expect(plan.refused[0].reason).toBe('tooMany');
  });

  it('counts inline images in the HTML', () => {
    expect(
      inlineImageBytes(
        '<p><img src="data:image/png;base64,AAAAAAAA"><img src="data:image/gif;base64,AAAA"></p>',
      ),
    ).toBe(9);
    expect(inlineImageBytes('<p>none</p>')).toBe(0);
  });

  it('formats sizes in the locale', () => {
    expect(formatSize(12, 'en')).toBe('12 B');
    expect(formatSize(1536, 'en')).toBe('1.5 KB');
    expect(formatSize(1536, 'es')).toBe('1,5 KB');
    expect(formatSize(25 * 1024 * 1024, 'en')).toBe('25 MB');
  });
});

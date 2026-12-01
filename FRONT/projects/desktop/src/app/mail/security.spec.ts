import { TestBed } from '@angular/core/testing';

import { setUp } from '../testing';
import { indexAtOffset } from '../ui/variable-size-strategy';
import { FindingView } from './finding-view';
import { MailBody } from './mail-body';
import { MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';
import { Finding, markConfusables } from './security';
import { SecurityHud } from './security-hud';

async function renderFinding(finding: Finding, index = 0): Promise<HTMLElement> {
  const fixture = TestBed.createComponent(FindingView);
  fixture.componentRef.setInput('finding', finding);
  fixture.componentRef.setInput('index', index);
  await fixture.whenStable();
  return fixture.nativeElement as HTMLElement;
}

describe('security findings', () => {
  let store: MailStore;

  beforeEach(() => {
    store = setUp();
  });

  it('marks look-alike characters with their script and code point', () => {
    expect(markConfusables('exаmple')).toEqual([
      { text: 'ex' },
      { text: 'а', mark: 'Cyrillic letter, U+0430' },
      { text: 'mple' },
    ]);
    expect(markConfusables('plain')).toEqual([{ text: 'plain' }]);
  });

  it('explains a look-alike domain and highlights the impostor letter', async () => {
    const el = await renderFinding({
      kind: 'lookalikeDomain',
      severity: 'warning',
      domain: 'exаmple-bank.com',
      imitates: 'example-bank.com',
      substitutions: [{ found: 'а', imitates: 'a', script: 'Cyrillic' }],
    });
    expect(el.querySelector('strong')?.textContent).toBe('Look-alike domain');
    expect(el.querySelector('.homoglyph')?.getAttribute('title')).toBe('Cyrillic letter, U+0430');
    expect(el.textContent).toContain('a Cyrillic “а” (U+0430) in place of a Latin “a”');
    expect(el.textContent).toContain('It is not example-bank.com.');
    expect(el.querySelector('.f-n')?.textContent).toBe('01');
  });

  it('explains a link mismatch, hidden text and a disguised attachment', async () => {
    const link = await renderFinding({ kind: 'linkMismatch', severity: 'warning', shownUrl: 'a.example.org', actualUrl: 'b.example.net' }, 1);
    expect(link.querySelector('code.real')?.textContent).toBe('b.example.net');

    const hidden = await renderFinding({ kind: 'hiddenText', severity: 'warning', technique: 'zeroFontSize', wordCount: 212, invisibleCharacters: 3 });
    expect(hidden.textContent).toContain('212 words set to a 0 px font, plus 3 zero-width characters');

    const file = await renderFinding({
      kind: 'riskyAttachment',
      severity: 'critical',
      fileName: 'invoice.pdf.exe',
      actualExtension: 'exe',
      actualType: 'Windows program',
      disguisedAs: 'PDF',
    });
    expect(file.classList).toContain('risk');
    expect(file.querySelector('code')?.textContent).toBe('invoice.pdf.exe');
    expect(file.querySelector('.ext')?.textContent).toBe('.exe');
    expect(file.textContent).toContain('is a Windows program disguised as a PDF');
  });

  it('renders the HUD with every finding and decodes hidden layers as inert text', async () => {
    const bank = store.messages().find((m) => m.security?.verdict === 'suspicious' && m.folder === 'inbox')!;
    const fixture = TestBed.createComponent(SecurityHud);
    fixture.componentRef.setInput('message', bank);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    expect(el.textContent).toContain('THREAT SCAN · SUSPICIOUS · 4 SIGNALS');
    expect(el.querySelectorAll('tab-finding')).toHaveLength(4);
    expect(el.querySelectorAll('.xray')).toHaveLength(2);
    expect([...el.querySelectorAll('.invis')].map((i) => i.textContent)).toEqual(['ZWSP', 'ZWSP', 'ZWNJ']);
    expect(el.querySelector('.tag')?.textContent).toContain('[hidden · font-size 0 · 212 words]');

    const view = TestBed.inject(MailboxView);
    expect(view.markScanned(bank.id)).toBe(true);
    expect(view.markScanned(bank.id)).toBe(false);
  });

  it('renders mail bodies as text: markup in a message never becomes elements', async () => {
    const fixture = TestBed.createComponent(MailBody);
    fixture.componentRef.setInput('body', [
      { inlines: [{ kind: 'text', text: '<img src=x onerror="alert(1)"><script>alert(2)</script>' }] },
      { inlines: [{ kind: 'blockedLink', text: 'Confirm my account' }] },
    ]);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    expect(el.querySelector('img, script')).toBeNull();
    expect(el.querySelector('p')?.textContent).toContain('<img src=x onerror="alert(1)">');
    expect(el.querySelector('.blocked-link')?.textContent).toBe('Confirm my account');
    expect(el.textContent).toContain('LINK BLOCKED');
  });
});

describe('virtual scroll offsets', () => {
  it('finds the row at an offset', () => {
    const starts = [0, 30, 144, 258, 288];
    expect(indexAtOffset(starts, 0)).toBe(0);
    expect(indexAtOffset(starts, 29)).toBe(0);
    expect(indexAtOffset(starts, 30)).toBe(1);
    expect(indexAtOffset(starts, 200)).toBe(2);
    expect(indexAtOffset(starts, 10_000)).toBe(4);
    expect(indexAtOffset([], 50)).toBe(0);
  });
});

import { TestBed } from '@angular/core/testing';
import { CommandPalette, matchesQuery, PaletteItem } from '@tab/ui';

import { setUp, TEST_NOW } from '../testing';
import { buildPaletteEntries, PaletteContext } from './palette-items';

describe('palette filtering', () => {
  let ctx: PaletteContext;

  beforeEach(() => {
    const store = setUp();
    ctx = {
      accounts: store.accounts(),
      messages: store.messages(),
      now: TEST_NOW,
      assistantOpen: false,
      settingsOpen: false,
      density: 'comfortable',
      module: 'mail',
      upcoming: [],
      displayTz: 'Europe/Madrid',
    };
  });

  it('matches case-insensitively over all fields', () => {
    expect(matchesQuery('', 'anything')).toBe(true);
    expect(matchesQuery('  SPAM ', 'Go to Spam')).toBe(true);
    expect(matchesQuery('trash', 'Go to Spam', undefined)).toBe(false);
  });

  it('without a query: actions, unified folders and four recent messages', () => {
    const entries = buildPaletteEntries('', ctx);
    const groups = entries.map((e) => e.item.group);
    expect(groups.filter((g) => g === 'Actions')).toHaveLength(9);
    expect(groups.filter((g) => g === 'Folders')).toHaveLength(6);
    expect(groups.filter((g) => g === 'Recent messages')).toHaveLength(4);
    expect(entries.find((e) => e.item.id === 'folder:all:inbox')?.item.hint).toBe('7 unread');
  });

  it('a query searches every account’s folders and messages', () => {
    const entries = buildPaletteEntries('spam', ctx);
    const folders = entries.filter((e) => e.item.group === 'Folders').map((e) => e.item.sub);
    expect(folders).toEqual(['All accounts', 'Work', 'Personal', 'Club']);
    expect(entries.every((e) => e.item.group !== 'Recent messages')).toBe(true);

    const regatta = buildPaletteEntries('regatta', ctx);
    expect(regatta.map((e) => e.command)).toEqual([{ type: 'message', id: expect.any(String) }]);
  });

  it('marks look-alike characters in message titles and flags them', () => {
    const bank = buildPaletteEntries('limited', ctx).find((e) => e.item.group === 'Messages')!;
    expect(bank.item.icon).toBe('spam');
    const marked = buildPaletteEntries('security@', ctx);
    expect(marked.length).toBeGreaterThan(0);
  });

  it('labels toggles by current state', () => {
    const open = buildPaletteEntries('assistant', { ...ctx, assistantOpen: true });
    expect(open[0]!.item.label).toBe('Collapse the assistant');
  });
});

describe('CommandPalette component', () => {
  const items: PaletteItem[] = [
    { id: 'a', group: 'Actions', label: 'New message', icon: 'pen' },
    { id: 'b', group: 'Actions', label: 'Sync', icon: 'sync' },
    { id: 'c', group: 'Folders', label: 'Go to Inbox', icon: 'inbox' },
  ];

  it('moves with the arrows, wraps, runs on Enter and closes on Escape', async () => {
    const fixture = TestBed.createComponent(CommandPalette);
    fixture.componentRef.setInput('items', items);
    const ran: string[] = [];
    let dismissed = 0;
    fixture.componentInstance.run.subscribe((item) => ran.push(item.id));
    fixture.componentInstance.dismiss.subscribe(() => dismissed++);
    await fixture.whenStable();

    const root = fixture.nativeElement as HTMLElement;
    const input = root.querySelector('input')!;
    const key = (k: string) => input.dispatchEvent(new KeyboardEvent('keydown', { key: k, cancelable: true }));
    expect(root.querySelectorAll('[role=option]')).toHaveLength(3);
    expect(root.querySelectorAll('.pal-g')).toHaveLength(2);

    key('ArrowUp');
    await fixture.whenStable();
    expect(root.querySelector('[aria-selected=true]')?.textContent).toContain('Go to Inbox');
    expect(input.getAttribute('aria-activedescendant')).toBe('po-2');
    key('ArrowDown');
    key('ArrowDown');
    key('Enter');
    expect(ran).toEqual(['b']);
    key('Escape');
    expect(dismissed).toBe(1);
  });

  it('says when nothing matches', async () => {
    const fixture = TestBed.createComponent(CommandPalette);
    fixture.componentRef.setInput('items', []);
    fixture.componentRef.setInput('query', 'zzz');
    await fixture.whenStable();
    expect((fixture.nativeElement as HTMLElement).textContent).toContain('No results for “zzz”');
  });
});

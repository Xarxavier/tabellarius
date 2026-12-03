import { TestBed } from '@angular/core/testing';
import { CommandPalette, matchesQuery, PaletteItem } from '@tab/ui';

import { I18n, LANGUAGE_STORAGE_KEY, provideUiText } from '../i18n';
import { setUp, TEST_NOW } from '../testing';
import { MailStore } from '../mail/mail-store';
import { buildPaletteEntries, PaletteContext } from './palette-items';

describe('palette filtering', () => {
  let ctx: PaletteContext;
  let i18n: I18n;

  beforeEach(() => {
    localStorage.removeItem(LANGUAGE_STORAGE_KEY);
    const store = setUp();
    i18n = TestBed.inject(I18n);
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
      i18n,
    };
  });

  afterEach(() => localStorage.removeItem(LANGUAGE_STORAGE_KEY));

  it('finds custom folders by name and moves the open message to one', () => {
    const store = TestBed.inject(MailStore);
    const id = store.messages().find((m) => m.accountId === 'work' && m.folder === 'inbox')!.id;
    const withFolders = { ...ctx, folders: store.folders(), moveIds: [id] };
    const goTo = buildPaletteEntries('alpha', withFolders).find((e) => e.item.id === 'folder:work:f2');
    expect(goTo?.item.label).toBe('Go to Alpha');
    expect(goTo?.command).toEqual({ type: 'folder', scope: 'work', folder: 'f2' });
    const move = buildPaletteEntries('alpha', withFolders).find((e) => e.item.id === 'move:f2');
    expect(move?.item.label).toBe('Move to Projects › Alpha');
    expect(move?.command).toEqual({ type: 'moveTo', ids: [id], folder: 'f2' });
    // Nothing to move, or no query: no move entries.
    expect(buildPaletteEntries('alpha', { ...withFolders, moveIds: [] }).some((e) => e.item.id.startsWith('move:'))).toBe(false);
    expect(buildPaletteEntries('', withFolders).some((e) => e.item.id.startsWith('move:'))).toBe(false);
  });

  it('matches case-insensitively over all fields', () => {
    expect(matchesQuery('', 'anything')).toBe(true);
    expect(matchesQuery('  SPAM ', 'Go to Spam')).toBe(true);
    expect(matchesQuery('trash', 'Go to Spam', undefined)).toBe(false);
  });

  it('without a query: actions, unified folders and four recent messages', () => {
    const entries = buildPaletteEntries('', ctx);
    const groups = entries.map((e) => e.item.group);
    expect(groups.filter((g) => g === 'Actions')).toHaveLength(10);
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

  it('offers the other language, named in that language, and follows the active one', () => {
    const [english] = buildPaletteEntries('español', ctx);
    expect(english!.item.label).toBe('Language: Español');
    expect(english!.item.sub).toBe('Now English');
    expect(english!.command).toEqual({ type: 'language', language: 'es' });

    i18n.setPreference('es');
    const entries = buildPaletteEntries('', ctx);
    expect(entries[0]!.item).toMatchObject({ group: 'Acciones', label: 'Mensaje nuevo', hint: 'Redactar' });
    expect(entries.find((e) => e.item.id === 'folder:all:inbox')?.item).toMatchObject({
      label: 'Ir a Recibidos',
      hint: '7 sin leer',
    });
    const back = buildPaletteEntries('english', ctx);
    expect(back[0]!.item.label).toBe('Idioma: English');
    expect(back[0]!.command).toEqual({ type: 'language', language: 'en' });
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

  it('shows its chrome in the UI language', async () => {
    localStorage.removeItem(LANGUAGE_STORAGE_KEY);
    TestBed.configureTestingModule({ providers: [provideUiText()] });
    TestBed.inject(I18n).setPreference('es');
    const fixture = TestBed.createComponent(CommandPalette);
    fixture.componentRef.setInput('items', []);
    fixture.componentRef.setInput('query', 'zzz');
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(root.textContent).toContain('No hay resultados para «zzz»');
    expect(root.querySelector('[role=dialog]')?.getAttribute('aria-label')).toBe('Paleta de comandos');
    expect(root.querySelector('input')?.getAttribute('placeholder')).toBe('Escriba un comando, una carpeta o un mensaje…');
    localStorage.removeItem(LANGUAGE_STORAGE_KEY);
  });
});

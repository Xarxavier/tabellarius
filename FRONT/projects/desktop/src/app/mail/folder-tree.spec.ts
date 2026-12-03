import { TestBed } from '@angular/core/testing';

import { I18n } from '../i18n';
import { Dock } from '../shell/dock';
import { ShellState } from '../shell/shell-state';
import { setUp, testProviders } from '../testing';
import { InMemoryMailStore } from '../testing/in-memory-mail-store';
import { FolderTree } from './folder-tree';
import { FolderNode, folderTree, treeRows } from './mail-queries';
import { MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';

const t = (key: string) =>
  key === 'mail.tree.favorites' ? 'Favorites' : key.replace('mail.folder.', '');
const labels = (nodes: readonly FolderNode[]) => nodes.map((n) => n.label);

describe('folder tree model', () => {
  it('puts the role folders in Favorites, then each account with its own tree', () => {
    const store = setUp();
    const tree = folderTree(store.folders(), store.accounts(), t);
    expect(labels(tree)).toEqual(['Favorites', 'Work', 'Personal', 'Club']);
    expect(labels(tree[0]!.children)).toEqual([
      'inbox',
      'sent',
      'drafts',
      'archive',
      'spam',
      'trash',
    ]);
    expect(tree[0]!.children.every((n) => n.scope === 'all' && n.kind === 'favorite')).toBe(true);

    const work = tree[1]!;
    expect(labels(work.children)).toEqual([
      'inbox',
      'sent',
      'drafts',
      'archive',
      'spam',
      'trash',
      'Clients',
      'Projects',
    ]);
    const projects = work.children.find((n) => n.label === 'Projects')!;
    expect(projects.children.map((n) => [n.label, n.folder, n.scope, n.unread])).toEqual([
      ['Alpha', 'f2', 'work', 2],
    ]);
    const clients = work.children.find((n) => n.label === 'Clients')!;
    expect(clients.selectable).toBe(false);
    expect(clients.children[0]!.label).toBe('Acme');
    expect(tree[2]!.children.find((n) => n.label === 'Old newsletters')!.subscribed).toBe(false);
  });

  it('lists every role while no folder is known yet', () => {
    const tree = folderTree([], [], t);
    expect(tree[0]!.children).toHaveLength(6);
  });

  it('shows headers open and folders closed until toggled', () => {
    const store = setUp();
    const tree = folderTree(store.folders(), store.accounts(), t);
    const shown = (toggled: string[]) => treeRows(tree, new Set(toggled)).map((r) => r.node.id);
    expect(shown([])).toContain('work:f1');
    expect(shown([])).not.toContain('work:f2');
    expect(shown(['work:f1'])).toContain('work:f2');
    expect(shown(['favorites'])).not.toContain('fav:inbox');
    const row = treeRows(tree, new Set(['work:f1'])).find((r) => r.node.id === 'work:f2')!;
    expect([row.level, row.parentId, row.posInSet, row.setSize]).toEqual([3, 'work:f1', 1, 1]);
  });
});

describe('FolderTree', () => {
  beforeEach(() => {
    try {
      localStorage.clear();
    } catch {
      // No storage in this environment.
    }
  });

  async function render() {
    TestBed.configureTestingModule({ imports: [FolderTree], providers: testProviders() });
    const fixture = TestBed.createComponent(FolderTree);
    fixture.detectChanges();
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    const item = (id: string) => el.querySelector<HTMLElement>(`[data-node="${id}"]`);
    const focused = () => (document.activeElement as HTMLElement | null)?.getAttribute('data-node');
    const key = async (k: string) => {
      const target =
        (document.activeElement as HTMLElement | null) ?? el.querySelector('[role="tree"]')!;
      target.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true }));
      fixture.detectChanges();
      await fixture.whenStable();
    };
    return { fixture, el, item, focused, key };
  }

  it('is a tree with one tab stop on the current folder', async () => {
    const { el, item } = await render();
    expect(el.querySelector('[role="tree"]')).not.toBeNull();
    const stops = [...el.querySelectorAll('[role="treeitem"]')].filter(
      (e) => e.getAttribute('tabindex') === '0',
    );
    expect(stops.map((e) => e.getAttribute('data-node'))).toEqual(['fav:inbox']);
    expect(item('fav:inbox')!.getAttribute('aria-current')).toBe('page');
    expect(item('favorites')!.getAttribute('aria-expanded')).toBe('true');
    expect(item('work:f1')!.getAttribute('aria-expanded')).toBe('false');
    expect(item('work:f1')!.getAttribute('aria-level')).toBe('2');
    expect(item('personal:f5')!.classList).toContain('dim');
    expect(item('personal:f5')!.getAttribute('aria-label')).toContain('(not subscribed)');
  });

  it('moves, opens, closes and jumps with the keyboard', async () => {
    const { item, focused, key } = await render();
    item('fav:inbox')!.focus();
    await key('ArrowDown');
    expect(focused()).toBe('fav:sent');
    await key('Home');
    expect(focused()).toBe('favorites');
    await key('ArrowLeft');
    expect(item('favorites')!.getAttribute('aria-expanded')).toBe('false');
    expect(item('fav:inbox')).toBeNull();
    await key('ArrowRight');
    expect(item('fav:inbox')).not.toBeNull();
    await key('ArrowRight');
    expect(focused()).toBe('fav:inbox');

    // Type-ahead: "pr" goes to Projects; Right opens it, Right again enters Alpha.
    await key('p');
    await key('r');
    expect(focused()).toBe('work:f1');
    await key('ArrowRight');
    await key('ArrowRight');
    expect(focused()).toBe('work:f2');
    await key('ArrowLeft');
    expect(focused()).toBe('work:f1');
    await key('End');
    expect(focused()).toBe('other:trash');
  });

  it('opens a custom folder in its account and remembers what is open', async () => {
    const { item, key } = await render();
    const view = TestBed.inject(MailboxView);
    const store = TestBed.inject(MailStore) as InMemoryMailStore;
    item('work:f1')!.focus();
    await key('ArrowRight');
    item('work:f2')!.focus();
    await key('Enter');
    expect([view.scope(), view.folder()]).toEqual(['work', 'f2']);
    expect(store.opened).toEqual(['f2']);
    expect(item('work:f2')!.getAttribute('aria-current')).toBe('page');

    // A group-only folder opens and closes instead of being shown.
    item('work:f3')!.click();
    expect(view.folder()).toBe('f2');

    TestBed.resetTestingModule();
    const again = await render();
    expect(again.item('work:f2')).not.toBeNull();
  });

  it('highlights a custom folder reached by jumping to one of its messages', async () => {
    const { fixture, item } = await render();
    const view = TestBed.inject(MailboxView);
    const store = TestBed.inject(MailStore);
    const id = store.messages().find((m) => m.accountId === 'work' && m.folder === 'inbox')!.id;
    store.move([id], 'f1');
    view.goTo(id);
    fixture.detectChanges();
    await fixture.whenStable();
    expect([view.scope(), view.folder()]).toEqual(['work', 'f1']);
    expect(item('work:f1')!.getAttribute('aria-current')).toBe('page');
    expect(item('fav:inbox')!.getAttribute('aria-current')).toBeNull();
  });

  it('speaks Spanish and remembers when the pane is hidden', async () => {
    const { fixture, item } = await render();
    TestBed.inject(I18n).setPreference('es');
    fixture.detectChanges();
    await fixture.whenStable();
    expect(item('favorites')!.textContent).toContain('Favoritos');
    expect(item('fav:inbox')!.textContent).toContain('Recibidos');
    expect(TestBed.inject(ShellState).folderPaneOpen()).toBe(true);
    TestBed.inject(ShellState).toggleFolderPane();

    TestBed.resetTestingModule();
    TestBed.configureTestingModule({ providers: testProviders() });
    expect(TestBed.inject(ShellState).folderPaneOpen()).toBe(false);
  });
});

describe('Dock with a custom folder open', () => {
  it('opens another account on its inbox, not on the folder of the first one', async () => {
    TestBed.configureTestingModule({ imports: [Dock], providers: testProviders() });
    const fixture = TestBed.createComponent(Dock);
    fixture.detectChanges();
    await fixture.whenStable();
    const view = TestBed.inject(MailboxView);
    view.navigate('all', 'f2');
    const orbs = [
      ...(fixture.nativeElement as HTMLElement).querySelectorAll<HTMLButtonElement>(
        'tab-orb button',
      ),
    ];
    orbs.find((b) => b.getAttribute('aria-label')?.startsWith('Personal'))!.click();
    expect([view.scope(), view.folder()]).toEqual(['personal', 'inbox']);
  });
});

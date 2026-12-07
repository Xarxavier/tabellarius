import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { setUp, TEST_NOW } from '../testing';
import { MailActions } from './mail-actions';
import {
  badgeCount,
  dateGroup,
  folderName,
  initials,
  listRows,
  visibleMessages,
} from './mail-queries';
import { InMemoryMailStore } from '../testing/in-memory-mail-store';
import { MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';

describe('mail queries', () => {
  it('groups dates relative to now', () => {
    expect(dateGroup(new Date(2026, 10, 18, 9, 0), TEST_NOW)).toBe('Today');
    expect(dateGroup(new Date(2026, 10, 17, 23, 59), TEST_NOW)).toBe('Yesterday');
    expect(dateGroup(new Date(2026, 10, 16, 12, 0), TEST_NOW)).toBe('Earlier');
  });

  it('filters by scope, folder and text, newest first, with group headers', () => {
    const store = setUp();
    const work = visibleMessages(store.messages(), 'work', 'inbox', '');
    expect(work.every((m) => m.accountId === 'work' && m.folder === 'inbox')).toBe(true);
    expect(work.map((m) => m.date.getTime())).toEqual(
      [...work.map((m) => m.date.getTime())].sort((a, b) => b - a),
    );

    expect(
      visibleMessages(store.messages(), 'all', 'inbox', 'REGATTA').map((m) => m.subject),
    ).toEqual(['Regatta schedule']);
    expect(
      visibleMessages(store.messages(), 'all', 'inbox', 'hand-over').map((m) => m.subject),
    ).toEqual(['Laptop refresh: pick a time slot']);

    const rows = listRows(visibleMessages(store.messages(), 'all', 'inbox', ''), TEST_NOW);
    expect(
      rows.filter((r) => r.kind === 'group').map((r) => r.kind === 'group' && r.label),
    ).toEqual(['Today', 'Yesterday', 'Earlier']);
  });

  it('builds initials', () => {
    expect(initials('Example Bank Security')).toBe('EB');
    expect(initials('design.lead@example.com')).toBe('DL');
    expect(initials('')).toBe('?');
  });
});

describe('MailboxView and MailActions', () => {
  let store: MailStore;
  let view: MailboxView;
  let actions: MailActions;

  beforeEach(() => {
    store = setUp();
    view = TestBed.inject(MailboxView);
    actions = TestBed.inject(MailActions);
  });

  afterEach(() => TestBed.inject(ToastService).clear());

  it('opening a message marks it read', () => {
    const unread = view.visible().find((m) => m.unread)!;
    view.select(unread.id);
    expect(view.selected()?.id).toBe(unread.id);
    expect(store.messages().find((m) => m.id === unread.id)?.unread).toBe(false);
  });

  it('deleting the selected message selects its neighbour, and undo restores it', () => {
    const ids = view.visibleIds();
    view.select(ids[1]!);
    actions.delete([ids[1]!]);
    expect(view.visibleIds()).not.toContain(ids[1]);
    expect(view.selectedId()).toBe(ids[2]);

    const toasts = TestBed.inject(ToastService);
    const toast = toasts.toasts().at(-1)!;
    expect(toast.message).toBe('1 message moved to Trash');
    toasts.undo(toast.id);
    expect(view.visibleIds()).toContain(ids[1]);
  });

  it('bulk-archives the checked messages', () => {
    view.navigate('work', 'inbox');
    view.setAllChecked(true);
    const checked = view.checkedIds();
    expect(checked.length).toBe(view.visibleIds().length);
    actions.archive(checked);
    expect(view.visibleIds()).toEqual([]);
    expect(view.checkedIds()).toEqual([]);
    expect(view.badge('work', 'inbox')).toBe(0);
  });

  it('goTo jumps to the message in its folder, unified scope, filter cleared', () => {
    const spam = store.messages().find((m) => m.folder === 'spam')!;
    view.navigate('work', 'inbox');
    view.query.set('nothing matches this');
    view.goTo(spam.id);
    expect(view.scope()).toBe('all');
    expect(view.folder()).toBe('spam');
    expect(view.query()).toBe('');
    expect(view.selected()?.id).toBe(spam.id);
  });
});

describe('custom folders', () => {
  it('opens a custom folder in its own account and syncs it on the way', () => {
    const store = setUp() as InMemoryMailStore;
    const view = TestBed.inject(MailboxView);
    view.navigate('all', 'f2');
    expect(view.scope()).toBe('work');
    expect(view.folder()).toBe('f2');
    expect(store.opened).toEqual(['f2']);
    expect(store.folders().find((f) => f.key === 'f2')!.synced).toBe(true);

    view.navigate('all', 'inbox');
    expect(view.scope()).toBe('all');
    expect(store.opened).toEqual(['f2']);
  });

  it('names role folders in the UI language and custom ones as the server does', () => {
    const store = setUp();
    const t = (key: string) => `[${key}]`;
    expect(folderName('spam', store.folders(), t)).toBe('[mail.folder.spam]');
    expect(folderName('f2', store.folders(), t)).toBe('Alpha');
    expect(folderName('f999', store.folders(), t)).toBe('f999');
  });

  it('goTo a message in a custom folder shows it in that folder of its own account', () => {
    const store = setUp();
    const view = TestBed.inject(MailboxView);
    const id = store.messages().find((m) => m.accountId === 'work' && m.folder === 'inbox')!.id;
    store.move([id], 'f2');
    view.navigate('all', 'inbox');
    view.goTo(id);
    expect([view.scope(), view.folder()]).toEqual(['work', 'f2']);
    expect(view.selected()?.id).toBe(id);
  });

  it('moves into a custom folder and shows it there', () => {
    const store = setUp();
    const id = store.messages().find((m) => m.accountId === 'work' && m.folder === 'inbox')!.id;
    store.move([id], 'f2');
    expect(visibleMessages(store.messages(), 'work', 'f2', '').map((m) => m.id)).toEqual([id]);
  });
});

describe('MailboxView derived state', () => {
  afterEach(() => TestBed.inject(ToastService).clear());

  it('badges match a full count and follow read and draft changes', () => {
    const store = setUp();
    const view = TestBed.inject(MailboxView);
    const scopes = ['all', 'work', 'personal', 'other'] as const;
    const check = () => {
      for (const scope of scopes)
        for (const folder of ['inbox', 'drafts', 'spam'] as const)
          expect(view.badge(scope, folder)).toBe(badgeCount(store.messages(), scope, folder));
    };
    check();
    const unread = store.messages().find((m) => m.folder === 'inbox' && m.unread)!;
    store.markRead([unread.id], true);
    check();
    expect(view.badge('all', 'inbox')).toBe(6);
  });

  it('the filter sees a message changed after it was first searched', () => {
    setUp();
    const store = TestBed.inject(MailStore) as InMemoryMailStore;
    const view = TestBed.inject(MailboxView);
    view.query.set('zebra crossing');
    expect(view.visible()).toEqual([]);
    const first = store.messages().find((m) => m.folder === 'inbox')!;
    store['all'].update((list) =>
      list.map((m) => (m.id === first.id ? { ...m, subject: 'Zebra crossing plans' } : m)),
    );
    expect(view.visible().map((m) => m.id)).toEqual([first.id]);
  });
});


import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { setUp, TEST_NOW } from '../testing';
import { MailActions } from './mail-actions';
import { dateGroup, initials, listRows, visibleMessages } from './mail-queries';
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
    expect(work.map((m) => m.date.getTime())).toEqual([...work.map((m) => m.date.getTime())].sort((a, b) => b - a));

    expect(visibleMessages(store.messages(), 'all', 'inbox', 'REGATTA').map((m) => m.subject)).toEqual(['Regatta schedule']);
    expect(visibleMessages(store.messages(), 'all', 'inbox', 'hand-over').map((m) => m.subject)).toEqual([
      'Laptop refresh: pick a time slot',
    ]);

    const rows = listRows(visibleMessages(store.messages(), 'all', 'inbox', ''), TEST_NOW);
    expect(rows.filter((r) => r.kind === 'group').map((r) => r.kind === 'group' && r.label)).toEqual([
      'Today',
      'Yesterday',
      'Earlier',
    ]);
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

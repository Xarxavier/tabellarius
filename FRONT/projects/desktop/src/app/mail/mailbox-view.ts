import { computed, inject, Injectable, signal } from '@angular/core';

import { CLOCK, MailStore } from './mail-store';
import { countsTowardBadge, inScope, listRows, visibleMessages } from './mail-queries';
import { FolderKey, isRoleFolder, Message, Scope } from './models';

/**
 * What the user is looking at: account scope, folder, filter, selection and checked messages.
 * Derived lists are computed from the store, so any store change re-renders consistently.
 */
@Injectable({ providedIn: 'root' })
export class MailboxView {
  private readonly store = inject(MailStore);
  private readonly now = inject(CLOCK);

  readonly scope = signal<Scope>('all');
  readonly folder = signal<FolderKey>('inbox');
  readonly query = signal('');
  readonly selectedId = signal<string | null>(null);
  private readonly checked = signal<ReadonlySet<string>>(new Set());

  /** Per-message decisions in the reading pane, kept while the app runs. */
  readonly imagesLoaded = signal<ReadonlySet<string>>(new Set());
  readonly revealedId = signal<string | null>(null);
  readonly scanned = signal<ReadonlySet<string>>(new Set());

  readonly visible = computed(() =>
    visibleMessages(this.store.messages(), this.scope(), this.folder(), this.query()),
  );
  readonly rows = computed(() => listRows(this.visible(), this.now()));
  readonly visibleIds = computed(() => this.visible().map((m) => m.id));
  readonly checkedIds = computed(() => this.visibleIds().filter((id) => this.checked().has(id)));
  readonly unreadVisible = computed(() => this.visible().filter((m) => m.unread).length);

  /** The selected message, while it belongs to the current scope and folder. */
  readonly selected = computed<Message | null>(() => {
    const id = this.selectedId();
    const message = id ? this.store.messages().find((m) => m.id === id) : undefined;
    return message && message.folder === this.folder() && inScope(message, this.scope())
      ? message
      : null;
  });

  /**
   * Every badge count at once (`scope|folder` → count), recomputed only when the mailbox
   * changes: the dock and folder pane ask for many badges on every render.
   */
  private readonly badges = computed(() => {
    const counts = new Map<string, number>();
    const add = (key: string) => counts.set(key, (counts.get(key) ?? 0) + 1);
    for (const m of this.store.messages()) {
      if (!countsTowardBadge(m)) continue;
      add(`all|${m.folder}`);
      add(`${m.accountId}|${m.folder}`);
    }
    return counts;
  });

  badge(scope: Scope, folder: FolderKey): number {
    return this.badges().get(`${scope}|${folder}`) ?? 0;
  }

  isChecked(id: string): boolean {
    return this.checked().has(id);
  }

  /** Opens a message (marking it read). */
  select(id: string): void {
    this.selectedId.set(id);
    const message = this.store.messages().find((m) => m.id === id);
    if (message?.unread) this.store.markRead([id], true);
  }

  /**
   * Shows a folder. A custom folder belongs to one account, so it is shown in that account's
   * scope, and is synced on the way (its mail is only fetched when it is opened).
   */
  navigate(scope: Scope, folder: FolderKey): void {
    const owner = isRoleFolder(folder)
      ? null
      : this.store.folders().find((f) => f.key === folder)?.accountId;
    this.scope.set(owner ?? scope);
    this.folder.set(folder);
    this.selectedId.set(null);
    this.checked.set(new Set());
    if (!isRoleFolder(folder)) void this.store.openFolder(folder);
  }

  /**
   * Shows a message wherever it is, with no filter: a role folder in the unified scope, a custom
   * folder in its own account's scope (where the folder tree shows it as current).
   */
  goTo(id: string): void {
    const message = this.store.messages().find((m) => m.id === id);
    if (!message) return;
    this.scope.set(isRoleFolder(message.folder) ? 'all' : message.accountId);
    this.folder.set(message.folder);
    this.query.set('');
    this.checked.set(new Set());
    this.select(id);
  }

  toggleChecked(id: string): void {
    this.checked.update((set) => {
      const next = new Set(set);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  }

  setAllChecked(all: boolean): void {
    this.checked.set(all ? new Set(this.visibleIds()) : new Set());
  }

  clearChecked(ids?: readonly string[]): void {
    if (!ids) {
      this.checked.set(new Set());
      return;
    }
    this.checked.update((set) => new Set([...set].filter((id) => !ids.includes(id))));
  }

  /**
   * Before messages leave the list: if the selected one goes, select its neighbour (the one
   * now at the same position), as mail clients do.
   */
  selectNeighbourAfterRemoving(ids: readonly string[], apply: () => void): void {
    const before = this.visibleIds();
    const selected = this.selectedId();
    const index = selected ? before.indexOf(selected) : -1;
    apply();
    this.clearChecked(ids);
    if (!selected || !ids.includes(selected)) return;
    const after = this.visibleIds();
    const next = after.length && index >= 0 ? after[Math.min(index, after.length - 1)]! : null;
    this.selectedId.set(null);
    if (next) this.select(next);
  }

  allowImages(id: string): void {
    this.imagesLoaded.update((set) => new Set(set).add(id));
  }

  setRevealed(id: string, open: boolean): void {
    this.revealedId.set(open ? id : null);
  }

  /** True the first time a message's hidden layers are revealed (plays the scan sweep). */
  markScanned(id: string): boolean {
    if (this.scanned().has(id)) return false;
    this.scanned.update((set) => new Set(set).add(id));
    return true;
  }
}

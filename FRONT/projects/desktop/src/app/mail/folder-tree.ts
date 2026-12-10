import { ChangeDetectionStrategy, Component, computed, ElementRef, inject, signal } from '@angular/core';
import { Icon, IconName } from '@tab/ui';

import { I18n, TPipe } from '../i18n';
import { Appearance } from '../shell/appearance';
import { ShellState } from '../shell/shell-state';
import { FolderNode, folderTree, initials, isExpanded, TreeRow, treeRows } from './mail-queries';
import { MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';
import { Account, FolderKey, isRoleFolder, Scope } from './models';

const TOGGLED_KEY = 'tabellarius.folderTree.toggled';
/** Gap between a compact sidebar item and its tooltip (px). */
const TIP_GAP = 10;

/** Two-letter monogram of an account label ("Lumen Studio" → "LS", "Personal" → "PE"). */
export function monogram(label: string): string {
  const letters = initials(label);
  if (letters.length > 1 || !/[A-Za-z0-9]/.test(label)) return letters;
  const word = label.replace(/[^A-Za-z0-9]/g, '');
  return (word.slice(0, 2) || letters).toUpperCase();
}
const TYPE_AHEAD_MS = 500;

function loadToggled(): ReadonlySet<string> {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(TOGGLED_KEY) ?? '[]');
    return new Set(Array.isArray(stored) ? stored.filter((x): x is string => typeof x === 'string') : []);
  } catch {
    return new Set();
  }
}

function saveToggled(toggled: ReadonlySet<string>): void {
  try {
    localStorage.setItem(TOGGLED_KEY, JSON.stringify([...toggled]));
  } catch {
    // Not remembered on this PC; the tree still works.
  }
}

/**
 * The sidebar: Favorites (role folders, unified) and each account (monogram, address, unread
 * count) with its folder tree. The current folder is drawn as a tab that runs into the content
 * panel (the shell's `tab-scope-outline` traces both). Compact (setting): monograms and icons
 * only, names in a tooltip. A WAI-ARIA tree: one tab stop (roving tabindex), arrows to move,
 * open and close, Home/End, type-ahead, Enter or Space to open.
 */
@Component({
  selector: 'tab-folder-tree',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, TPipe],
  host: {
    role: 'navigation',
    '[attr.aria-label]': "i18n.t('mail.tree.region')",
    '[class.compact]': 'appearance.compactSidebar()',
  },
  template: `
    <div
      class="tree"
      role="tree"
      [attr.aria-label]="'mail.tree.region' | t"
      (keydown)="onKeydown($event)"
      (scroll)="tip.set(null)"
    >
      @for (row of rows(); track row.node.id) {
        @let node = row.node;
        @let n = count(node);
        @let current = isCurrent(node);
        @let account = accountOf(node);
        <div
          role="treeitem"
          [class]="rowClass(node)"
          [class.dim]="!node.subscribed"
          [class.inert]="!node.selectable && node.kind === 'folder'"
          [class.open]="node.children.length && expanded(node)"
          [style.--depth]="row.level - 2"
          [style.--c]="account?.color ?? null"
          [attr.id]="domId(node.id)"
          [attr.data-node]="node.id"
          [attr.tabindex]="focusId() === node.id ? 0 : -1"
          [attr.aria-level]="row.level"
          [attr.aria-setsize]="row.setSize"
          [attr.aria-posinset]="row.posInSet"
          [attr.aria-expanded]="node.children.length ? expanded(node) : null"
          [attr.aria-selected]="node.selectable ? current : null"
          [attr.aria-current]="current ? 'page' : null"
          [attr.aria-label]="itemLabel(node, n)"
          (click)="activate(row)"
          (focus)="focused.set(node.id); showTip($event, node, n)"
          (blur)="tip.set(null)"
          (mouseenter)="showTip($event, node, n)"
          (mouseleave)="tip.set(null)"
        >
          @switch (node.kind) {
            @case ('group') {
              <span class="chev" aria-hidden="true"><tab-icon name="chevRight" size="ico-sm" /></span>
              <span class="label">{{ node.label }}</span>
              @if (favoritesUnread(); as unread) {
                <span class="n" aria-hidden="true">{{ 'mail.tree.unread' | t: { n: unread } }}</span>
              }
            }
            @case ('account') {
              <span class="mono" aria-hidden="true">
                {{ monogram(node.label) }}
                @if (n) {
                  <span class="num">{{ n }}</span>
                }
              </span>
              <span class="txt">
                <span class="t">{{ node.label }}</span>
                @if (account) {
                  <span class="s">{{ account.email }}</span>
                }
              </span>
              @if (n) {
                <span class="unr" aria-hidden="true">{{ n }}</span>
              }
              <span class="chev" aria-hidden="true"><tab-icon name="chevRight" size="ico-sm" /></span>
            }
            @default {
              @if (node.children.length) {
                <span class="twisty" aria-hidden="true"><tab-icon name="chevRight" size="ico-sm" /></span>
              }
              @if (icon(node); as name) {
                <tab-icon [name]="name" />
              }
              <span class="label">{{ node.label }}</span>
              @if (n) {
                <span class="cnt" [class.hot]="node.folder !== 'drafts'" aria-hidden="true">{{ n }}</span>
                @if (node.folder !== 'drafts') {
                  <span class="pip" aria-hidden="true"></span>
                }
              }
            }
          }
        </div>
      }
    </div>
    @if (tip(); as t) {
      <div class="ftip" role="tooltip" [style.top.px]="t.top" [style.left.px]="t.left">{{ t.text }}</div>
    }
  `,
  styleUrl: './folder-tree.css',
})
export class FolderTree {
  protected readonly store = inject(MailStore);
  protected readonly view = inject(MailboxView);
  protected readonly shell = inject(ShellState);
  protected readonly i18n = inject(I18n);
  protected readonly appearance = inject(Appearance);
  private readonly host = inject(ElementRef<HTMLElement>);
  protected readonly monogram = monogram;
  /** Tooltip of the compact sidebar (fixed position, so the scrolling tree never clips it). */
  protected readonly tip = signal<{ text: string; top: number; left: number } | null>(null);
  private readonly accounts = computed(() => new Map(this.store.accounts().map((a) => [a.id, a])));
  /** Unread mail across every account's inbox, shown on the Favorites header. */
  protected readonly favoritesUnread = computed(() => this.view.badge('all', 'inbox'));

  /** Ids whose open/closed state differs from the default (see `isExpanded`), remembered. */
  private readonly toggled = signal<ReadonlySet<string>>(loadToggled());
  private readonly tree = computed(() =>
    folderTree(this.store.folders(), this.store.accounts(), (key) => this.i18n.t(key)),
  );
  protected readonly rows = computed(() => treeRows(this.tree(), this.toggled()));
  protected readonly focused = signal<string | null>(null);
  /** The one item in the tab order: the focused one, else the current folder, else the first. */
  protected readonly focusId = computed(() => {
    const rows = this.rows();
    const focused = this.focused();
    if (focused && rows.some((r) => r.node.id === focused)) return focused;
    return rows.find((r) => this.isCurrent(r.node))?.node.id ?? rows[0]?.node.id ?? null;
  });
  private typed = '';
  private typedAt = 0;

  protected accountOf(node: FolderNode): Account | undefined {
    return node.scope === 'all' ? undefined : this.accounts().get(node.scope);
  }

  protected rowClass(node: FolderNode): string {
    switch (node.kind) {
      case 'group':
        return 'group';
      case 'account':
        return 'acct';
      default:
        return node.kind === 'favorite' ? 'tab fold fav' : 'tab fold';
    }
  }

  /** Compact sidebar: the item's name (and account) beside it. */
  protected showTip(event: Event, node: FolderNode, n: number): void {
    if (!this.appearance.compactSidebar()) return;
    const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const side = (this.host.nativeElement as HTMLElement).getBoundingClientRect();
    const account = node.kind === 'folder' ? this.accountOf(node) : undefined;
    const label = this.itemLabel(node, n);
    this.tip.set({
      text: account ? `${account.label} · ${label}` : node.kind === 'account' ? `${label} · ${this.accountOf(node)?.email ?? ''}` : label,
      top: rect.top + rect.height / 2,
      left: side.right + TIP_GAP,
    });
  }

  protected expanded(node: FolderNode): boolean {
    return isExpanded(node, this.toggled());
  }

  protected domId(id: string): string {
    return `ftree-${id.replace(/[^A-Za-z0-9_-]/g, '_')}`;
  }

  protected icon(node: FolderNode): IconName | null {
    if (node.kind === 'group' || node.kind === 'account') return null;
    return node.folder && isRoleFolder(node.folder) ? node.folder : 'folder';
  }

  protected isCurrent(node: FolderNode): boolean {
    if (!node.folder || !node.selectable || this.shell.settingsOpen()) return false;
    return this.view.folder() === node.folder && this.view.scope() === node.scope;
  }

  /** Unread count shown: local for role folders, the server's for custom folders. */
  protected count(node: FolderNode): number {
    if (node.kind === 'account') return this.view.badge(node.scope, 'inbox');
    if (!node.folder || !node.selectable) return 0;
    if (!isRoleFolder(node.folder)) return node.unread ?? this.view.badge(node.scope, node.folder);
    return this.view.badge(node.scope, node.folder);
  }

  protected itemLabel(node: FolderNode, n: number): string {
    let label = node.label;
    if (n) {
      label = this.i18n.t(node.folder === 'drafts' ? 'mail.list.folderDrafts' : 'mail.list.folderUnread', {
        folder: label,
        n,
      });
    }
    return node.subscribed ? label : this.i18n.t('mail.tree.unsubscribed', { folder: label });
  }

  private setExpanded(node: FolderNode, open: boolean): void {
    if (!node.children.length || this.expanded(node) === open) return;
    this.toggled.update((set) => {
      const next = new Set(set);
      if (!next.delete(node.id)) next.add(node.id);
      saveToggled(next);
      return next;
    });
  }

  /**
   * Opens the folder; headers and folders that only group others open or close instead. An
   * account without folders yet (first sync not done) opens that account, as nothing could expand.
   */
  protected activate(row: TreeRow): void {
    const node = row.node;
    this.focused.set(node.id);
    if (node.kind === 'account' && !node.children.length) {
      // A custom folder belongs to one account: another account opens on its inbox.
      const folder = this.view.folder();
      this.open(node.scope, isRoleFolder(folder) ? folder : 'inbox');
      return;
    }
    if (!node.folder || !node.selectable) {
      this.setExpanded(node, !this.expanded(node));
      return;
    }
    this.open(node.scope, node.folder);
  }

  private open(scope: Scope, folder: FolderKey): void {
    this.shell.settingsOpen.set(false);
    this.shell.module.set('mail');
    this.view.navigate(scope, folder);
  }

  protected onKeydown(event: KeyboardEvent): void {
    const rows = this.rows();
    const index = rows.findIndex((r) => r.node.id === this.focusId());
    if (index < 0) return;
    const row = rows[index]!;
    const go = (i: number) => this.focusRow(rows[Math.max(0, Math.min(rows.length - 1, i))]!);
    switch (event.key) {
      case 'ArrowDown':
        go(index + 1);
        break;
      case 'ArrowUp':
        go(index - 1);
        break;
      case 'Home':
        go(0);
        break;
      case 'End':
        go(rows.length - 1);
        break;
      case 'ArrowRight':
        if (!row.node.children.length) return;
        if (this.expanded(row.node)) go(index + 1);
        else this.setExpanded(row.node, true);
        break;
      case 'ArrowLeft':
        if (row.node.children.length && this.expanded(row.node)) this.setExpanded(row.node, false);
        else if (row.parentId) go(rows.findIndex((r) => r.node.id === row.parentId));
        else return;
        break;
      case 'Enter':
      case ' ':
        this.activate(row);
        break;
      default:
        if (event.key.length !== 1 || event.ctrlKey || event.altKey || event.metaKey) return;
        this.typeAhead(event.key, rows, index);
        break;
    }
    event.preventDefault();
  }

  /** Moves to the next item whose name starts with what was typed (letters typed quickly add up). */
  private typeAhead(key: string, rows: readonly TreeRow[], index: number): void {
    const now = Date.now();
    this.typed = now - this.typedAt > TYPE_AHEAD_MS ? key : this.typed + key;
    this.typedAt = now;
    const prefix = this.typed.toLocaleLowerCase(this.i18n.locale());
    const start = this.typed.length === 1 ? index + 1 : index;
    for (let k = 0; k < rows.length; k++) {
      const candidate = rows[(start + k) % rows.length]!;
      if (candidate.node.label.toLocaleLowerCase(this.i18n.locale()).startsWith(prefix)) {
        this.focusRow(candidate);
        return;
      }
    }
  }

  private focusRow(row: TreeRow): void {
    this.focused.set(row.node.id);
    const el = (this.host.nativeElement as HTMLElement).querySelector<HTMLElement>(
      `[data-node="${CSS.escape(row.node.id)}"]`,
    );
    el?.focus();
  }
}

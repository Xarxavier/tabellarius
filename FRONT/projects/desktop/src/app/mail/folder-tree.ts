import { ChangeDetectionStrategy, Component, computed, ElementRef, inject, signal } from '@angular/core';
import { Icon, IconName } from '@tab/ui';

import { I18n, TPipe } from '../i18n';
import { ShellState } from '../shell/shell-state';
import { FolderNode, folderTree, isExpanded, TreeRow, treeRows } from './mail-queries';
import { MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';
import { isRoleFolder } from './models';

const TOGGLED_KEY = 'tabellarius.folderTree.toggled';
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
 * The folder pane between the dock and the message list: Favorites (role folders, unified) and
 * each account's folder tree, with unread counts. A WAI-ARIA tree: one tab stop (roving
 * tabindex), arrows to move, open and close, Home/End, type-ahead, Enter or Space to open.
 */
@Component({
  selector: 'tab-folder-tree',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, TPipe],
  host: { class: 'glass', role: 'navigation', '[attr.aria-label]': "i18n.t('mail.tree.region')" },
  template: `
    <div class="head">
      <span class="title">{{ 'mail.tree.region' | t }}</span>
      <button
        class="icon-btn"
        type="button"
        [attr.aria-label]="'mail.tree.hide' | t"
        [title]="'mail.tree.hide' | t"
        (click)="shell.toggleFolderPane()"
      >
        <tab-icon name="chevLeft" size="ico-sm" />
      </button>
    </div>
    <div class="tree" role="tree" [attr.aria-label]="'mail.tree.region' | t" (keydown)="onKeydown($event)">
      @for (row of rows(); track row.node.id) {
        @let node = row.node;
        @let n = count(node);
        @let current = isCurrent(node);
        <div
          class="item"
          role="treeitem"
          [class.header]="node.kind === 'group' || node.kind === 'account'"
          [class.dim]="!node.subscribed"
          [class.inert]="!node.selectable && node.kind === 'folder'"
          [class.current]="current"
          [style.--depth]="row.level - 1"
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
          (focus)="focused.set(node.id)"
        >
          @if (node.children.length) {
            <span class="twisty" [class.open]="expanded(node)" aria-hidden="true">
              <tab-icon name="chevRight" size="ico-sm" />
            </span>
          } @else {
            <span class="twisty" aria-hidden="true"></span>
          }
          @if (icon(node); as name) {
            <tab-icon [name]="name" size="ico-sm" />
          }
          <span class="label">{{ node.label }}</span>
          @if (n) {
            <span class="cnt" aria-hidden="true">{{ n }}</span>
          }
        </div>
      }
    </div>
  `,
  styles: `
    :host {
      width: var(--hud-folder-pane);
      flex: none;
      border-radius: var(--hud-radius-xl);
      display: flex;
      flex-direction: column;
      min-height: 0;
      overflow: hidden;
    }
    .head {
      display: flex;
      align-items: center;
      gap: 6px;
      padding: 14px 10px 6px 16px;
    }
    .title {
      flex: 1;
      font-family: var(--hud-font-mono);
      font-size: 10.5px;
      letter-spacing: 0.12em;
      text-transform: uppercase;
      color: var(--hud-text-3);
    }
    .head .icon-btn {
      width: var(--hud-hit);
      height: var(--hud-hit);
    }
    .tree {
      flex: 1;
      min-height: 0;
      overflow-y: auto;
      padding: 2px 8px 12px;
    }
    .item {
      display: flex;
      align-items: center;
      gap: 6px;
      min-height: var(--hud-hit);
      padding: 0 8px 0 calc(4px + var(--depth) * var(--hud-tree-indent));
      border-radius: var(--hud-radius-m);
      color: var(--hud-text-2);
      font-size: 13px;
      cursor: pointer;
      outline: none;
    }
    .item:hover {
      background: var(--hud-tint-hover);
      color: var(--hud-text);
    }
    .item:focus-visible {
      box-shadow: inset 0 0 0 1px var(--hud-accent-1);
    }
    .item.header {
      margin-top: 8px;
      font-family: var(--hud-font-mono);
      font-size: 10.5px;
      letter-spacing: 0.12em;
      text-transform: uppercase;
      color: var(--hud-text-3);
    }
    .item.current {
      color: var(--hud-text);
      background: linear-gradient(
        135deg,
        color-mix(in srgb, var(--hud-accent-1) 20%, transparent),
        color-mix(in srgb, var(--hud-accent-2) 20%, transparent)
      );
      box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--hud-accent-1) 38%, transparent);
    }
    .item.dim {
      opacity: 0.55;
    }
    .item.inert {
      cursor: default;
      color: var(--hud-text-3);
    }
    .twisty {
      width: var(--hud-icon-sm);
      flex: none;
      display: inline-flex;
      transition: transform 0.15s ease;
    }
    .twisty.open {
      transform: rotate(90deg);
    }
    .label {
      flex: 1;
      min-width: 0;
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }
    .cnt {
      font-family: var(--hud-font-mono);
      font-size: 11px;
      color: var(--hud-accent-1);
    }
    @media (prefers-reduced-motion: reduce) {
      .twisty {
        transition: none;
      }
    }
  `,
})
export class FolderTree {
  protected readonly store = inject(MailStore);
  protected readonly view = inject(MailboxView);
  protected readonly shell = inject(ShellState);
  protected readonly i18n = inject(I18n);
  private readonly host = inject(ElementRef<HTMLElement>);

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

  /** Opens the folder; headers and folders that only group others open or close instead. */
  protected activate(row: TreeRow): void {
    const node = row.node;
    this.focused.set(node.id);
    if (!node.folder || !node.selectable) {
      this.setExpanded(node, !this.expanded(node));
      return;
    }
    this.shell.settingsOpen.set(false);
    this.shell.module.set('mail');
    this.view.navigate(node.scope, node.folder);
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

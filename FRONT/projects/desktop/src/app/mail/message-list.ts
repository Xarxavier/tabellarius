import { CdkVirtualScrollViewport, ScrollingModule, VIRTUAL_SCROLL_STRATEGY } from '@angular/cdk/scrolling';
import {
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  ElementRef,
  inject,
  viewChild,
} from '@angular/core';
import { Badge, EmptyState, Icon } from '@tab/ui';

import { Appearance } from '../shell/appearance';
import { Avatar } from '../ui/avatar';
import { VariableSizeScrollStrategy } from '../ui/variable-size-strategy';
import { MailActions } from './mail-actions';
import { formatListTime, ListRow } from './mail-queries';
import { CLOCK, MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';
import { FOLDERS, folderLabel, FolderId, isFlaggedBySecurity, Message, previewText } from './models';

/**
 * Rendered heights (px) used by the virtual scroll strategy, measured on the approved design.
 * A card's height depends on its meta row: hidden (`none`), account pip only, or with a badge.
 * Every row adds the 6 px gap below it; the first row also gets the list's 2 px top padding.
 */
export const ROW_HEIGHTS = {
  gap: 6,
  listTop: 2,
  group: 27,
  comfortable: { none: 76, pip: 91, badge: 103.5 },
  compact: { none: 51, pip: 63, badge: 75.5 },
} as const;

/** What a card shows on its last line. */
export type MetaKind = keyof (typeof ROW_HEIGHTS)['comfortable'];

const EMPTY_TEXT: Partial<Record<FolderId, [string, string]>> = {
  trash: ['Trash is empty', 'Deleted mail waits here before it is gone for good.'],
  spam: ['No spam', 'Mail the security scan catches will wait here, links and attachments blocked.'],
  drafts: ['No drafts', 'Unsent messages are saved here automatically.'],
  sent: ['Nothing sent yet', 'Messages you send from this account show up here.'],
  archive: ['Archive is empty', 'Archive keeps mail out of your way without deleting it.'],
};

/** The list card: title, folder pills, filter, bulk bar and the virtualized stacked cards. */
@Component({
  selector: 'tab-message-list',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [ScrollingModule, Avatar, Badge, EmptyState, Icon],
  providers: [VariableSizeScrollStrategy, { provide: VIRTUAL_SCROLL_STRATEGY, useExisting: VariableSizeScrollStrategy }],
  host: { class: 'glass', role: 'region', 'aria-label': 'Messages' },
  templateUrl: './message-list.html',
  styleUrl: './message-list.css',
})
export class MessageList {
  protected readonly view = inject(MailboxView);
  protected readonly store = inject(MailStore);
  private readonly actions = inject(MailActions);
  private readonly appearance = inject(Appearance);
  private readonly strategy = inject(VariableSizeScrollStrategy);
  private readonly host = inject(ElementRef<HTMLElement>);
  private readonly now = inject(CLOCK);
  private readonly viewport = viewChild(CdkVirtualScrollViewport);

  protected readonly folders = FOLDERS;

  protected readonly title = computed(() =>
    this.view.scope() === 'all' && this.view.folder() === 'inbox' ? 'Unified inbox' : folderLabel(this.view.folder()),
  );
  protected readonly scopeLabel = computed(() => {
    const scope = this.view.scope();
    if (scope === 'all') return 'All accounts';
    const account = this.store.accounts().find((a) => a.id === scope);
    return account ? `${account.label} · ${account.kind}` : '';
  });
  protected readonly empty = computed<[string, string]>(() => {
    const q = this.view.query().trim();
    if (q) return ['No matches', `Nothing in this folder matches “${q}”.`];
    return (
      EMPTY_TEXT[this.view.folder()] ?? ['All caught up', 'Nothing new in orbit. You will see it the moment something lands.']
    );
  });
  protected readonly allChecked = computed(
    () => this.view.visibleIds().length > 0 && this.view.checkedIds().length === this.view.visibleIds().length,
  );
  /** The card reachable with Tab (roving tabindex). */
  protected readonly tabStop = computed(() => {
    const ids = this.view.visibleIds();
    const selected = this.view.selectedId();
    return selected && ids.includes(selected) ? selected : (ids[0] ?? null);
  });
  private readonly rowSizes = computed(() => this.view.rows().map((row, i) => this.rowHeight(row, i)));

  constructor() {
    effect(() => this.strategy.setSizes(this.rowSizes()));
  }

  /** Height of a row, gap and (for the first row) list padding included. */
  protected rowHeight(row: ListRow, index: number): number {
    const top = index === 0 ? ROW_HEIGHTS.listTop : 0;
    if (row.kind === 'group') return top + ROW_HEIGHTS.group + ROW_HEIGHTS.gap;
    const cards = this.appearance.density() === 'compact' ? ROW_HEIGHTS.compact : ROW_HEIGHTS.comfortable;
    return top + cards[this.metaKind(row.message)] + ROW_HEIGHTS.gap;
  }

  /** Badges win over the account pip; with neither the meta row is not rendered. */
  protected metaKind(message: Message): MetaKind {
    if (this.flagged(message) || message.verified || message.folder === 'drafts') return 'badge';
    return this.view.scope() === 'all' ? 'pip' : 'none';
  }

  protected trackRow = (_: number, row: ListRow) => row.key;

  protected accountColor(message: Message): string {
    return this.store.accounts().find((a) => a.id === message.accountId)?.color ?? 'var(--hud-accent-1)';
  }

  protected accountLabel(message: Message): string {
    return this.store.accounts().find((a) => a.id === message.accountId)?.label ?? '';
  }

  protected isMine(message: Message): boolean {
    return message.folder === 'sent' || message.folder === 'drafts';
  }

  protected who(message: Message): string {
    return this.isMine(message) ? `To: ${message.to}` : message.from.name;
  }

  protected flagged(message: Message): boolean {
    return isFlaggedBySecurity(message);
  }

  protected time(message: Message): string {
    return formatListTime(message.date, this.now());
  }

  protected snippet(message: Message): string {
    return previewText(message.body).slice(0, 140);
  }

  protected cardLabel(message: Message): string {
    return [
      message.unread ? 'Unread' : '',
      this.who(message),
      message.subject,
      this.time(message),
      this.view.scope() === 'all' ? `${this.accountLabel(message)} account` : '',
      this.flagged(message) ? 'Flagged by security' : '',
    ]
      .filter(Boolean)
      .join('. ');
  }

  protected openFolder(folder: FolderId): void {
    this.view.navigate(this.view.scope(), folder);
  }

  protected onFilter(event: Event): void {
    this.view.query.set((event.target as HTMLInputElement).value);
  }

  protected open(id: string): void {
    this.view.select(id);
    this.focusCard(id);
  }

  protected bulk(action: 'read' | 'archive' | 'delete' | 'clear'): void {
    const ids = this.view.checkedIds();
    switch (action) {
      case 'clear':
        this.view.clearChecked();
        break;
      case 'read':
        this.actions.markRead(ids);
        break;
      case 'archive':
        this.actions.archive(ids);
        break;
      case 'delete':
        this.actions.delete(ids);
        break;
    }
  }

  protected onCardKeydown(event: KeyboardEvent, id: string): void {
    const ids = this.view.visibleIds();
    if (!ids.length) return;
    let i = ids.indexOf(this.view.selectedId() ?? '');
    if (i < 0) i = ids.indexOf(id);
    switch (event.key) {
      case 'ArrowDown':
        i = Math.min(ids.length - 1, i + 1);
        break;
      case 'ArrowUp':
        i = Math.max(0, i - 1);
        break;
      case 'Home':
        i = 0;
        break;
      case 'End':
        i = ids.length - 1;
        break;
      case 'Delete': {
        event.preventDefault();
        const selected = this.view.selectedId();
        if (selected) {
          this.actions.delete([selected]);
          const next = this.view.selectedId();
          if (next) this.focusCard(next);
        }
        return;
      }
      case 'x':
      case 'X':
        event.preventDefault();
        this.view.toggleChecked(ids[i]!);
        return;
      default:
        return;
    }
    event.preventDefault();
    this.open(ids[i]!);
  }

  /** Brings a card into view (it may not be rendered yet) and focuses it. */
  private focusCard(id: string): void {
    const index = this.view.rows().findIndex((row) => row.key === id);
    this.strategy.ensureVisible(index);
    this.viewport()?.checkViewportSize();
    const tryFocus = (attempt: number) => {
      const el = (this.host.nativeElement as HTMLElement).querySelector<HTMLElement>(
        `[data-open="${CSS.escape(id)}"]`,
      );
      if (el) el.focus();
      else if (attempt < 5) requestAnimationFrame(() => tryFocus(attempt + 1));
    };
    requestAnimationFrame(() => tryFocus(0));
  }
}

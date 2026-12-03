import {
  afterNextRender,
  ChangeDetectionStrategy,
  Component,
  computed,
  ElementRef,
  inject,
  input,
  output,
  signal,
  viewChild,
} from '@angular/core';
import { Icon } from '@tab/ui';

import { I18n, TPipe } from '../i18n';
import { MailActions } from './mail-actions';
import { moveTargets, MoveTarget } from './mail-queries';
import { MailStore } from './mail-store';
import { isRoleFolder } from './models';

/**
 * "Move to…": a filterable list of the folders the given messages can go to (combobox +
 * listbox). Enter moves to the highlighted folder, Escape closes.
 */
@Component({
  selector: 'tab-move-picker',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, TPipe],
  host: {
    class: 'move-picker',
    role: 'dialog',
    '[attr.aria-label]': "i18n.t('mail.move.title')",
    '(focusout)': 'onFocusOut($event)',
  },
  template: `
    <label class="find">
      <tab-icon name="search" size="ico-sm" />
      <span class="sr-only">{{ 'mail.move.filter' | t }}</span>
      <input
        #filter
        type="text"
        role="combobox"
        aria-autocomplete="list"
        aria-expanded="true"
        autocomplete="off"
        [attr.aria-controls]="listId"
        [attr.aria-activedescendant]="active() ? optionId(active()!) : null"
        [placeholder]="'mail.move.filter' | t"
        [value]="query()"
        (input)="onInput($event)"
        (keydown)="onKeydown($event)"
      />
    </label>
    <ul class="options" role="listbox" [attr.id]="listId" [attr.aria-label]="'mail.move.title' | t">
      @for (target of shown(); track target.key) {
        <li
          role="option"
          [attr.id]="optionId(target)"
          [attr.aria-selected]="active()?.key === target.key"
          [class.active]="active()?.key === target.key"
          (mousedown)="$event.preventDefault()"
          (click)="choose(target)"
        >
          <tab-icon [name]="iconOf(target)" size="ico-sm" />
          <span>{{ target.label }}</span>
        </li>
      } @empty {
        <li class="none" role="presentation">{{ 'mail.move.none' | t }}</li>
      }
    </ul>
    @if (mixed()) {
      <p class="note">{{ 'mail.move.mixedAccounts' | t }}</p>
    }
  `,
  styles: `
    :host {
      position: absolute;
      z-index: 20;
      top: calc(100% + 6px);
      right: 0;
      width: 260px;
      display: flex;
      flex-direction: column;
      gap: 6px;
      padding: 8px;
      border-radius: var(--hud-radius-m);
      background: var(--hud-popover);
      border: 1px solid var(--hud-line-2);
      box-shadow: var(--hud-shadow-pop);
      color: var(--hud-text);
      text-align: left;
    }
    .find {
      display: flex;
      align-items: center;
      gap: 8px;
      height: var(--hud-hit);
      padding: 0 10px;
      border-radius: var(--hud-radius-m);
      background: var(--hud-well);
      border: 1px solid var(--hud-line);
      color: var(--hud-text-3);
    }
    .find input {
      flex: 1;
      min-width: 0;
      border: 0;
      background: transparent;
      color: var(--hud-text);
      font: inherit;
      font-size: 13px;
      outline: none;
    }
    .options {
      list-style: none;
      margin: 0;
      padding: 0;
      max-height: 260px;
      overflow-y: auto;
    }
    .options li {
      display: flex;
      align-items: center;
      gap: 8px;
      min-height: var(--hud-hit);
      padding: 0 10px;
      border-radius: var(--hud-radius-m);
      font-size: 13px;
      color: var(--hud-text-2);
      cursor: pointer;
    }
    .options li span {
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }
    .options li.active,
    .options li:hover {
      color: var(--hud-text);
      background: var(--hud-tint-hover);
    }
    .options li.none {
      cursor: default;
      color: var(--hud-text-3);
    }
    .note {
      margin: 0;
      font-size: 11.5px;
      color: var(--hud-text-3);
    }
  `,
})
export class MovePicker {
  private readonly store = inject(MailStore);
  private readonly actions = inject(MailActions);
  protected readonly i18n = inject(I18n);
  private readonly filter = viewChild.required<ElementRef<HTMLInputElement>>('filter');
  private readonly host = inject(ElementRef<HTMLElement>);

  /** The messages to move. */
  readonly ids = input.required<readonly string[]>();
  /** Closed: after a move, or dismissed (`false`). */
  readonly closed = output<boolean>();

  private static sequence = 0;
  protected readonly listId = `move-list-${++MovePicker.sequence}`;
  protected readonly query = signal('');
  private readonly options = computed(() =>
    moveTargets(this.ids(), this.store.messages(), this.store.folders(), (key) => this.i18n.t(key)),
  );
  protected readonly mixed = computed(() => this.options().mixed);
  protected readonly shown = computed(() => {
    const q = this.query().trim().toLocaleLowerCase(this.i18n.locale());
    const all = this.options().targets;
    return q ? all.filter((o) => o.label.toLocaleLowerCase(this.i18n.locale()).includes(q)) : all;
  });
  private readonly activeIndex = signal(0);
  protected readonly active = computed<MoveTarget | null>(() => {
    const list = this.shown();
    return list[Math.min(this.activeIndex(), list.length - 1)] ?? null;
  });

  constructor() {
    afterNextRender(() => this.filter().nativeElement.focus());
  }

  /** Focus leaving the picker closes it (its trigger toggles it itself). */
  protected onFocusOut(event: FocusEvent): void {
    const next = event.relatedTarget as HTMLElement | null;
    if (next && (this.host.nativeElement.contains(next) || next.hasAttribute('data-move-trigger'))) return;
    this.closed.emit(false);
  }

  protected optionId(target: MoveTarget): string {
    return `${this.listId}-${target.key}`;
  }

  protected iconOf(target: MoveTarget) {
    return isRoleFolder(target.key) ? target.key : ('folder' as const);
  }

  protected onInput(event: Event): void {
    this.query.set((event.target as HTMLInputElement).value);
    this.activeIndex.set(0);
  }

  protected onKeydown(event: KeyboardEvent): void {
    const count = this.shown().length;
    switch (event.key) {
      case 'ArrowDown':
        this.activeIndex.set(count ? (this.activeIndex() + 1) % count : 0);
        break;
      case 'ArrowUp':
        this.activeIndex.set(count ? (this.activeIndex() - 1 + count) % count : 0);
        break;
      case 'Enter': {
        const target = this.active();
        if (target) this.choose(target);
        break;
      }
      case 'Escape':
        this.closed.emit(false);
        break;
      default:
        return;
    }
    event.preventDefault();
    event.stopPropagation();
  }

  protected choose(target: MoveTarget): void {
    this.actions.move(this.ids(), target.key);
    this.closed.emit(true);
  }
}

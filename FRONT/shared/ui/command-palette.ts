import {
  afterNextRender,
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  ElementRef,
  Injector,
  inject,
  input,
  model,
  output,
  signal,
  viewChild,
} from '@angular/core';

import { Icon, IconName } from './icon';
import { UI_TEXT } from './ui-text';

/** A piece of text; `mark` highlights it (for example a homoglyph) with that explanation. */
export interface TextSegment {
  readonly text: string;
  readonly mark?: string;
}

export interface PaletteItem {
  readonly id: string;
  readonly group: string;
  readonly label: string;
  /** Optional rich label (same text as `label`, with marked segments). */
  readonly segments?: readonly TextSegment[];
  readonly sub?: string;
  readonly icon: IconName;
  readonly hint?: string;
}

/** Case-insensitive "contains" match over the given fields. An empty query matches everything. */
export function matchesQuery(query: string, ...fields: readonly (string | undefined)[]): boolean {
  const q = query.trim().toLowerCase();
  return !q || fields.join(' ').toLowerCase().includes(q);
}

/**
 * Ctrl+K command palette (combobox + listbox). The host filters `items` from `query`;
 * the palette handles keyboard selection and emits `run` or `dismiss`.
 */
@Component({
  selector: 'tab-command-palette',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon],
  template: `
    <div class="scrim" (click)="dismiss.emit()"></div>
    <div class="palette" role="dialog" aria-modal="true" [attr.aria-label]="text().palette">
      <div class="pal-in">
        <tab-icon name="search" />
        <label class="sr-only" for="pal-q">{{ text().paletteSearchLabel }}</label>
        <input
          #search
          id="pal-q"
          type="text"
          role="combobox"
          aria-expanded="true"
          aria-controls="pal-list"
          aria-autocomplete="list"
          autocomplete="off"
          [attr.aria-activedescendant]="items().length ? 'po-' + active() : null"
          [placeholder]="text().palettePlaceholder"
          [value]="query()"
          (input)="onInput($event)"
          (keydown)="onKeydown($event)"
        />
        <kbd>Esc</kbd>
      </div>
      <ul class="pal-list" id="pal-list" role="listbox" [attr.aria-label]="text().paletteResults">
        @for (row of rows(); track row.key) {
          @if (row.item; as item) {
            <li
              class="pal-opt"
              role="option"
              [id]="'po-' + row.index"
              [attr.aria-selected]="row.index === active()"
              (click)="run.emit(item)"
              (mousemove)="active.set(row.index)"
            >
              <span class="pal-ic" aria-hidden="true"><tab-icon [name]="item.icon" /></span>
              <span class="pal-tx">
                <span>
                  @if (item.segments; as segments) {
                    @for (s of segments; track $index) {
                      @if (s.mark) {
                        <span class="homoglyph" [title]="s.mark">{{ s.text }}</span>
                      } @else {
                        {{ s.text }}
                      }
                    }
                  } @else {
                    {{ item.label }}
                  }
                </span>
                @if (item.sub) {
                  <small>{{ item.sub }}</small>
                }
              </span>
              @if (item.hint) {
                <span class="pal-hint">{{ item.hint }}</span>
              }
            </li>
          } @else {
            <li class="pal-g" role="presentation">{{ row.group }}</li>
          }
        } @empty {
          <li class="pal-empty" role="presentation">{{ text().paletteNoResults(query().trim()) }}</li>
        }
      </ul>
      <div class="pal-foot">
        <span><kbd>↑</kbd><kbd>↓</kbd> {{ text().paletteMove }}</span><span><kbd>Enter</kbd> {{ text().paletteRun }}</span><span><kbd>Esc</kbd> {{ text().paletteClose }}</span>
      </div>
    </div>
  `,
  styleUrl: './command-palette.css',
})
export class CommandPalette {
  readonly items = input.required<readonly PaletteItem[]>();
  readonly query = model('');
  readonly run = output<PaletteItem>();
  readonly dismiss = output<void>();

  protected readonly text = inject(UI_TEXT);
  protected readonly active = signal(0);
  private readonly search = viewChild.required<ElementRef<HTMLInputElement>>('search');
  private readonly host = inject(ElementRef<HTMLElement>);
  private readonly injector = inject(Injector);

  /** Group headers interleaved with options; option indexes count options only. */
  protected readonly rows = computed(() => {
    const rows: { key: string; group: string; index: number; item?: PaletteItem }[] = [];
    let last: string | null = null;
    this.items().forEach((item, index) => {
      if (item.group !== last) {
        rows.push({ key: `g:${item.group}:${index}`, group: item.group, index: -1 });
        last = item.group;
      }
      rows.push({ key: item.id, group: item.group, index, item });
    });
    return rows;
  });

  constructor() {
    // New results: back to the first one.
    effect(() => {
      this.items();
      this.active.set(0);
    });
    afterNextRender(() => this.search().nativeElement.focus());
  }

  protected onInput(event: Event): void {
    this.query.set((event.target as HTMLInputElement).value);
  }

  protected onKeydown(event: KeyboardEvent): void {
    const count = this.items().length;
    switch (event.key) {
      case 'ArrowDown':
        if (!count) return;
        event.preventDefault();
        this.move((this.active() + 1) % count);
        break;
      case 'ArrowUp':
        if (!count) return;
        event.preventDefault();
        this.move((this.active() - 1 + count) % count);
        break;
      case 'Home':
        if (!count || !event.ctrlKey) return;
        event.preventDefault();
        this.move(0);
        break;
      case 'Enter': {
        event.preventDefault();
        const item = this.items()[this.active()];
        if (item) this.run.emit(item);
        break;
      }
      case 'Escape':
        event.preventDefault();
        event.stopPropagation();
        this.dismiss.emit();
        break;
      case 'Tab':
        // Focus stays in the palette while it is open.
        event.preventDefault();
        break;
    }
  }

  private move(index: number): void {
    this.active.set(index);
    afterNextRender(
      () => {
        const el = (this.host.nativeElement as HTMLElement).querySelector(`#po-${index}`);
        el?.scrollIntoView?.({ block: 'nearest' });
      },
      { injector: this.injector },
    );
  }
}

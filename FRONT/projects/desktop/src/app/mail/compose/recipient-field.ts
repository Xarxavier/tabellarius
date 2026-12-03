import {
  ChangeDetectionStrategy,
  Component,
  computed,
  ElementRef,
  input,
  model,
  signal,
  viewChild,
} from '@angular/core';
import { Icon } from '@tab/ui';

import { TPipe } from '../../i18n';
import { KnownAddress, parseRecipients, Recipient, suggest } from './recipients';

/**
 * A To/Cc/Bcc field: recipients as chips, typed text committed on Enter, Tab, comma, semicolon
 * or leaving the field, and suggestions from addresses already on this PC.
 */
@Component({
  selector: 'tab-recipient-field',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, TPipe],
  template: `
    <label [for]="fieldId()">{{ label() }}</label>
    <div class="chips" (click)="focus()">
      @for (r of recipients(); track r.email) {
        <span
          class="rcp"
          [class.invalid]="!r.valid"
          [attr.title]="
            r.valid
              ? r.name
                ? r.email
                : null
              : ('mail.compose.invalidRecipient' | t: { address: r.email })
          "
        >
          <span class="chip-text">{{ r.name || r.email }}</span>
          <button
            type="button"
            class="chip-x"
            [attr.aria-label]="'mail.compose.removeRecipient' | t: { address: r.email }"
            (click)="remove(r); $event.stopPropagation()"
          >
            <tab-icon name="x" size="ico-sm" />
          </button>
        </span>
      }
      <input
        #input
        type="text"
        autocomplete="off"
        role="combobox"
        aria-autocomplete="list"
        [id]="fieldId()"
        [attr.aria-expanded]="open()"
        [attr.aria-controls]="fieldId() + '-list'"
        [attr.aria-activedescendant]="open() ? fieldId() + '-opt-' + active() : null"
        [attr.aria-invalid]="invalid() ? 'true' : null"
        [value]="text()"
        (input)="onInput($event)"
        (keydown)="onKeydown($event)"
        (blur)="commit()"
        (paste)="onPaste($event)"
      />
    </div>
    @if (open()) {
      <ul
        class="suggestions"
        role="listbox"
        [id]="fieldId() + '-list'"
        [attr.aria-label]="'mail.compose.suggestions' | t"
      >
        @for (s of suggestions(); track s.email; let i = $index) {
          <li
            role="option"
            [id]="fieldId() + '-opt-' + i"
            [class.active]="i === active()"
            [attr.aria-selected]="i === active()"
            (mousedown)="pick(s); $event.preventDefault()"
          >
            @if (s.name) {
              <span class="s-name">{{ s.name }}</span>
            }
            <span class="s-email">{{ s.email }}</span>
          </li>
        }
      </ul>
    }
  `,
  styleUrl: './recipient-field.css',
})
export class RecipientField {
  readonly label = input.required<string>();
  readonly fieldId = input.required<string>();
  readonly known = input<readonly KnownAddress[]>([]);
  readonly recipients = model<readonly Recipient[]>([]);

  protected readonly text = signal('');
  protected readonly active = signal(0);
  private readonly input = viewChild.required<ElementRef<HTMLInputElement>>('input');

  protected readonly suggestions = computed(() =>
    suggest(this.known(), this.text(), this.recipients()),
  );
  protected readonly open = computed(() => this.suggestions().length > 0);
  protected readonly invalid = computed(() => this.recipients().some((r) => !r.valid));

  focus(): void {
    this.input().nativeElement.focus();
  }

  /** Commits what is typed (also called before sending or saving). */
  commit(): void {
    const typed = this.text().trim();
    if (!typed) return;
    this.add(parseRecipients(typed));
    this.text.set('');
  }

  private add(list: readonly Recipient[]): void {
    const have = new Set(this.recipients().map((r) => r.email.toLowerCase()));
    const fresh = list.filter((r) => !have.has(r.email.toLowerCase()));
    if (fresh.length) this.recipients.set([...this.recipients(), ...fresh]);
  }

  protected remove(r: Recipient): void {
    this.recipients.set(this.recipients().filter((x) => x !== r));
    this.focus();
  }

  protected pick(s: KnownAddress): void {
    this.add([{ name: s.name, email: s.email, valid: true }]);
    this.text.set('');
    this.active.set(0);
  }

  protected onInput(event: Event): void {
    const value = (event.target as HTMLInputElement).value;
    this.active.set(0);
    if (/[,;]\s*$/.test(value)) {
      this.text.set(value.replace(/[,;]\s*$/, ''));
      this.commit();
      (event.target as HTMLInputElement).value = '';
    } else {
      this.text.set(value);
    }
  }

  protected onPaste(event: ClipboardEvent): void {
    const pasted = event.clipboardData?.getData('text/plain') ?? '';
    if (!/[,;\n]/.test(pasted)) return;
    event.preventDefault();
    this.add(parseRecipients(pasted.replace(/\r?\n/g, ',')));
  }

  protected onKeydown(event: KeyboardEvent): void {
    const list = this.suggestions();
    if (event.key === 'ArrowDown' && list.length) {
      event.preventDefault();
      this.active.set((this.active() + 1) % list.length);
    } else if (event.key === 'ArrowUp' && list.length) {
      event.preventDefault();
      this.active.set((this.active() - 1 + list.length) % list.length);
    } else if ((event.key === 'Enter' || event.key === 'Tab') && !event.ctrlKey && !event.metaKey) {
      if (list.length) {
        event.preventDefault();
        this.pick(list[this.active()]);
      } else if (this.text().trim()) {
        if (event.key === 'Enter') event.preventDefault();
        this.commit();
      }
    } else if (event.key === 'Escape' && list.length) {
      event.preventDefault();
      event.stopPropagation();
      this.text.set('');
    } else if (event.key === 'Backspace' && !this.text() && this.recipients().length) {
      const last = this.recipients()[this.recipients().length - 1];
      this.recipients.set(this.recipients().slice(0, -1));
      this.text.set(last.name ? `${last.name} <${last.email}>` : last.email);
      event.preventDefault();
    }
  }
}

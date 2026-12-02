import {
  afterNextRender,
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  ElementRef,
  inject,
  Injector,
  output,
  viewChild,
} from '@angular/core';
import { Badge, Icon } from '@tab/ui';

import { I18n, TPipe } from '../i18n';
import { ConfusableText } from '../mail/confusable-text';
import { formatListTime } from '../mail/mail-queries';
import { CLOCK, MailStore } from '../mail/mail-store';
import { MailboxView } from '../mail/mailbox-view';
import { isFlaggedBySecurity, Message } from '../mail/models';
import { AssistantService } from './assistant.service';

/** Assistant side panel: feed with inbox summary and confirmation cards, chips and composer. */
@Component({
  selector: 'tab-assistant-panel',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Badge, ConfusableText, Icon, TPipe],
  host: {
    class: 'glass edge',
    role: 'complementary',
    '[attr.aria-label]': 'regionLabel()',
    '(keydown.escape)': 'onEscape($event)',
  },
  templateUrl: './assistant-panel.html',
  styleUrl: './assistant-panel.css',
})
export class AssistantPanel {
  protected readonly assistant = inject(AssistantService);
  private readonly store = inject(MailStore);
  private readonly view = inject(MailboxView);
  private readonly now = inject(CLOCK);
  private readonly injector = inject(Injector);
  private readonly i18n = inject(I18n);
  protected readonly regionLabel = computed(() => this.i18n.t('assistant.title'));
  readonly collapse = output<void>();

  private readonly feedEl = viewChild.required<ElementRef<HTMLElement>>('feed');
  private readonly askInput = viewChild.required<ElementRef<HTMLInputElement>>('ask');

  protected readonly summary = computed(() => {
    const messages = this.store.messages();
    const inbox = messages.filter((m) => m.folder === 'inbox');
    return {
      unread: inbox.filter((m) => m.unread).length,
      accounts: this.store.accounts().length,
      needsReply: inbox.filter((m) => m.needsReply),
      flagged: messages.filter((m) => isFlaggedBySecurity(m) && (m.folder === 'inbox' || m.folder === 'spam')),
    };
  });

  /** "You have {unread} across {accounts}." with the unread count left as a slot (rendered bold). */
  protected readonly unreadSentence = computed(() =>
    this.i18n.parts('assistant.unreadAcross', {
      accounts: this.i18n.t('assistant.accountCount', { n: this.summary().accounts }),
    }),
  );

  constructor() {
    afterNextRender(() => this.askInput().nativeElement.focus());
    // Keep the newest entry in view.
    effect(() => {
      this.assistant.feed();
      afterNextRender(
        () => {
          const feed = this.feedEl().nativeElement;
          feed.scrollTop = feed.scrollHeight;
        },
        { injector: this.injector },
      );
    });
  }

  protected accountLabel(m: Message): string {
    return this.store.accounts().find((a) => a.id === m.accountId)?.label ?? '';
  }

  protected time(m: Message): string {
    return formatListTime(m.date, this.now(), this.i18n.locale());
  }

  protected targetOf(id: string): Message | undefined {
    return this.store.messages().find((m) => m.id === id);
  }

  protected goTo(id: string): void {
    this.view.goTo(id);
  }

  protected resolve(index: number, confirmed: boolean): void {
    this.assistant.resolve(index, confirmed);
    this.askInput().nativeElement.focus();
  }

  protected submit(event: Event): void {
    event.preventDefault();
    const input = this.askInput().nativeElement;
    this.assistant.ask(input.value);
    input.value = '';
    input.focus();
  }

  protected onEscape(event: Event): void {
    event.preventDefault();
    this.collapse.emit();
  }
}

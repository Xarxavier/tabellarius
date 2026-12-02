import {
  afterNextRender,
  ChangeDetectionStrategy,
  Component,
  computed,
  ElementRef,
  inject,
  input,
  OnInit,
  signal,
  viewChild,
} from '@angular/core';
import { Icon, ToastService } from '@tab/ui';

import { I18n, MessageKey, TPipe } from '../i18n';
import { ComposeRequest, ShellState } from '../shell/shell-state';
import { Draft, MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';

/**
 * Window titles the shell and the reading pane pass in English (`ComposeRequest.title`); shown
 * in the active language. Titles passed already localized are shown as they are.
 */
const TITLES: Readonly<Record<string, MessageKey>> = {
  'New message': 'mail.compose.title.new',
  Reply: 'mail.compose.title.reply',
  'Reply all': 'mail.compose.title.replyAll',
  Forward: 'mail.compose.title.forward',
  Draft: 'mail.compose.title.draft',
};

/** Compose window: new message, reply, forward or draft. Closing keeps a draft. */
@Component({
  selector: 'tab-compose',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, TPipe],
  host: { role: 'dialog', 'aria-labelledby': 'c-title', '(keydown)': 'onKeydown($event)' },
  templateUrl: './compose.html',
  styleUrl: './compose.css',
})
export class Compose implements OnInit {
  readonly request = input.required<ComposeRequest>();
  protected readonly store = inject(MailStore);
  private readonly shell = inject(ShellState);
  private readonly view = inject(MailboxView);
  private readonly toasts = inject(ToastService);
  private readonly i18n = inject(I18n);

  protected readonly accountId = signal('');
  protected readonly to = signal('');
  protected readonly cc = signal('');
  protected readonly subject = signal('');
  protected readonly text = signal('');
  protected readonly error = signal(false);
  protected readonly title = computed(() => {
    const title = this.request().title;
    const key = TITLES[title];
    return key ? this.i18n.t(key) : title;
  });
  /** Why the chosen From account can't send, or `null`. */
  protected readonly sendBlocked = computed(() =>
    this.store.accounts().find((a) => a.id === this.accountId())?.canSend === false
      ? this.i18n.t('mail.compose.cannotSend')
      : null,
  );

  private readonly toInput = viewChild.required<ElementRef<HTMLInputElement>>('toInput');
  private readonly bodyInput = viewChild.required<ElementRef<HTMLTextAreaElement>>('bodyInput');

  constructor() {
    afterNextRender(() => {
      if (this.request().to) {
        const body = this.bodyInput().nativeElement;
        body.focus();
        body.setSelectionRange(0, 0);
      } else {
        this.toInput().nativeElement.focus();
      }
    });
  }

  ngOnInit(): void {
    const r = this.request();
    const scope = this.view.scope();
    this.accountId.set(r.accountId ?? (scope !== 'all' ? scope : (this.store.accounts()[0]?.id ?? '')));
    this.to.set(r.to ?? '');
    this.cc.set(r.cc ?? '');
    this.subject.set(r.subject ?? '');
    this.text.set(r.text ?? '');
  }

  protected value(event: Event): string {
    return (event.target as HTMLInputElement).value;
  }

  private draft(): Draft {
    return {
      draftId: this.request().draftId,
      accountId: this.accountId(),
      to: this.to().trim(),
      cc: this.cc().trim(),
      subject: this.subject().trim(),
      text: this.text(),
    };
  }

  private reopen(draft: Draft, draftId?: string): void {
    this.shell.openCompose({ ...this.request(), ...draft, text: draft.text, draftId });
  }

  protected send(): void {
    if (this.sendBlocked()) return;
    const draft = this.draft();
    if (!draft.to) {
      this.error.set(true);
      this.toInput().nativeElement.focus();
      return;
    }
    const undo = this.store.send(draft);
    this.shell.compose.set(null);
    const email = this.store.accounts().find((a) => a.id === draft.accountId)?.email ?? '';
    this.toasts.show(this.i18n.t('mail.toast.sentFrom', { email }), () => {
      undo();
      this.reopen(draft, draft.draftId);
    });
  }

  protected close(): void {
    const draft = this.draft();
    this.shell.compose.set(null);
    if (draft.to || draft.subject || draft.text.trim()) {
      this.store.saveDraft(draft);
      this.toasts.show(this.i18n.t('mail.toast.savedToDrafts'));
    }
  }

  protected discard(): void {
    const draft = this.draft();
    const undo = draft.draftId ? this.store.discardDraft(draft.draftId) : () => undefined;
    this.shell.compose.set(null);
    this.toasts.show(this.i18n.t('mail.toast.draftDiscarded'), () => {
      undo();
      this.reopen(draft, draft.draftId);
    });
  }

  protected onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      this.close();
    } else if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      this.send();
    }
  }
}

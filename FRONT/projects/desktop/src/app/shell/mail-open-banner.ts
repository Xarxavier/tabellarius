import { ChangeDetectionStrategy, Component, computed, inject, signal } from '@angular/core';
import { Icon } from '@tab/ui';

import { I18n, TPipe } from '../i18n';
import { MailStore } from '../mail/mail-store';

/**
 * Shown under the title bar when the desktop side could not open the mail store (a fault, no
 * answer in time, or another copy keeping it): what happened and "Try again". Never a spinner
 * that waits forever.
 */
@Component({
  selector: 'tab-mail-open-banner',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, TPipe],
  template: `
    @if (store.openError(); as error) {
      <section class="glass edge open-banner" role="alert">
        <span class="ob-icon" aria-hidden="true"><tab-icon name="warning" /></span>
        <p>{{ text() }}</p>
        <button
          class="btn btn-primary"
          type="button"
          [disabled]="retrying()"
          [attr.aria-busy]="retrying() || null"
          (click)="retry()"
        >
          {{ 'mail.open.retry' | t }}
        </button>
      </section>
    }
  `,
  styles: `
    :host {
      display: block;
      flex: none;
    }
    .open-banner {
      display: flex;
      align-items: center;
      gap: 16px;
      margin: 0 16px 10px;
      padding: 12px 14px 12px 16px;
      border-radius: var(--hud-radius-l);
    }
    .ob-icon {
      flex: none;
      display: inline-flex;
      color: var(--hud-warn);
    }
    p {
      flex: 1;
      min-width: 0;
      font-size: 13px;
      color: var(--hud-text-2);
    }
  `,
})
export class MailOpenBanner {
  protected readonly store = inject(MailStore);
  private readonly i18n = inject(I18n);
  protected readonly retrying = signal(false);

  protected readonly text = computed(() =>
    this.i18n.t('mail.open.failed', { error: this.i18n.error(this.store.openError()) }),
  );

  protected async retry(): Promise<void> {
    this.retrying.set(true);
    try {
      await this.store.retryOpen();
    } finally {
      this.retrying.set(false);
    }
  }
}

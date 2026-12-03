import {
  afterNextRender,
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  ElementRef,
  inject,
  Injector,
  untracked,
  viewChild,
} from '@angular/core';
import { Icon } from '@tab/ui';

import { I18n, MessageKey, TPipe } from '../i18n';
import { UpdateNotice, UpdateService } from './update.service';

/** Failure codes with their own wording; anything else gets the generic text. */
const FAILURE_TEXT: Readonly<Record<string, MessageKey>> = {
  tabUpdateHashMismatch: 'update.failedHash',
  tabUpdateSizeMismatch: 'update.failedHash',
  tabUpdateNetwork: 'update.failedNetwork',
  tabUpdateHttpStatus: 'update.failedNetwork',
  tabUpdateRestartFailed: 'update.failedRestart',
  tabUpdateRollbackFailed: 'update.failedRollback',
  tabUpdateNoSpace: 'update.failedSpace',
  tabUpdateSignatureMissing: 'update.failedSignature',
  tabUpdateSignatureInvalid: 'update.failedSignature',
};

const HEADINGS: Readonly<Record<UpdateNotice, MessageKey>> = {
  available: 'update.available',
  rollbackFailed: 'update.attention',
  signatureRefused: 'update.signatureHeading',
  checkFailing: 'update.cantCheck',
};

/**
 * "Tabellarius x.y.z is available" banner under the title bar: "Update now" (download, verify,
 * install, restart; progress and errors shown here) and "Later" (hides it for this version).
 * Copies not installed with the installer only get the hint to run it again. It also says when
 * an interrupted update could not be undone, and, quietly, when updates could not be checked
 * for about a day.
 */
@Component({
  selector: 'tab-update-banner',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, TPipe],
  template: `
    @if (update.notice() && update.status(); as s) {
      <section
        #banner
        class="glass edge update-banner"
        [class.is-quiet]="update.notice() === 'checkFailing'"
        role="region"
        tabindex="-1"
        [attr.aria-label]="'update.label' | t"
        [attr.aria-busy]="update.busy() || null"
      >
        <span class="ub-icon" aria-hidden="true"><tab-icon name="download" /></span>
        <div class="ub-text">
          <h2>{{ heading() | t: { v: s.available ?? '' } }}</h2>
          <p role="status">{{ detail() }}</p>
          @if (percent(); as p) {
            <div
              class="bar is-live"
              role="progressbar"
              aria-valuemin="0"
              aria-valuemax="100"
              [attr.aria-valuenow]="p"
              [attr.aria-label]="'update.progress' | t"
            >
              <span [style.width.%]="p"></span>
            </div>
          }
        </div>
        <div class="ub-actions">
          @if (s.available && s.canInstall && !update.busy()) {
            <button #primary class="btn btn-primary" type="button" (click)="update.install()">
              {{ (s.phase.state === 'failed' ? 'update.retry' : 'update.now') | t }}
            </button>
          }
          @if (!update.busy() && update.notice() !== 'rollbackFailed') {
            <button class="btn btn-quiet" type="button" (click)="update.later()">
              {{ 'update.later' | t }}
            </button>
          }
        </div>
      </section>
    }
  `,
  styles: `
    :host {
      display: block;
      flex: none;
    }
    .update-banner {
      display: flex;
      align-items: center;
      gap: 16px;
      margin: 0 16px 10px;
      padding: 12px 14px 12px 16px;
      border-radius: var(--hud-radius-l);
    }
    .update-banner:focus {
      outline: none;
    }
    .update-banner.is-quiet {
      padding-block: 8px;
    }
    .update-banner.is-quiet .ub-icon {
      color: var(--hud-text-2);
    }
    .ub-icon {
      width: var(--hud-icon-button);
      height: var(--hud-icon-button);
      flex: none;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      border-radius: var(--hud-radius-m);
      color: var(--hud-accent-1);
      background: var(--hud-tint-hover);
    }
    .ub-text {
      flex: 1;
      min-width: 0;
      display: grid;
      gap: 4px;
    }
    h2 {
      font-size: 14px;
    }
    p {
      font-size: 13px;
      color: var(--hud-text-2);
    }
    .bar {
      margin-top: 4px;
      max-width: 420px;
    }
    .ub-actions {
      flex: none;
      display: flex;
      gap: 8px;
    }
  `,
})
export class UpdateBanner {
  protected readonly update = inject(UpdateService);
  private readonly i18n = inject(I18n);
  private readonly injector = inject(Injector);
  private readonly banner = viewChild<ElementRef<HTMLElement>>('banner');
  private readonly primary = viewChild<ElementRef<HTMLButtonElement>>('primary');

  /** Download progress in whole percent while downloading, else `null`. */
  protected readonly percent = computed(() => {
    const phase = this.update.status()?.phase;
    if (phase?.state !== 'downloading') return null;
    return Math.max(
      1,
      Math.min(100, Math.floor((phase.received * 100) / Math.max(phase.total, 1))),
    );
  });

  protected readonly heading = computed(() => HEADINGS[this.update.notice() ?? 'available']);

  protected readonly detail = computed(() => {
    const s = this.update.status();
    if (!s) return '';
    if (this.update.notice() === 'checkFailing') return this.i18n.t('update.cantCheckDetail');
    switch (s.phase.state) {
      case 'downloading':
        return this.i18n.t('update.downloading', { p: this.percent() ?? 0 });
      case 'installing':
        return this.i18n.t('update.installing');
      case 'restarting':
        return this.i18n.t('update.restarting');
      case 'failed':
        return this.i18n.t(FAILURE_TEXT[s.phase.code] ?? 'update.failed');
      default:
        return this.i18n.t(s.canInstall ? 'update.youHave' : 'update.runInstaller', {
          c: s.current,
        });
    }
  });

  constructor() {
    // The notification was clicked: move focus to the banner's main action once it is rendered.
    effect(() => {
      if (!this.update.focusRequests()) return;
      untracked(() =>
        afterNextRender(
          () => (this.primary()?.nativeElement ?? this.banner()?.nativeElement)?.focus(),
          { injector: this.injector },
        ),
      );
    });
  }
}

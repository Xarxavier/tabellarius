import { ChangeDetectionStrategy, Component, computed, inject } from '@angular/core';
import { GyroLoader } from '@tab/ui';

import { AccountSyncProgress } from '../mail/mail-store';
import { MailStore } from '../mail/mail-store';
import { SyncService } from '../mail/sync.service';
import { I18n, TPipe } from '../i18n';

/** Full-stage overlay while syncing: gyroscope loader + per-account progress. */
@Component({
  selector: 'tab-sync-overlay',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [GyroLoader, TPipe],
  template: `
    <div class="sync-card" role="status" aria-live="polite">
      <tab-gyro-loader [progress]="sync.overall()" />
      <div class="intro">
        <h2>{{ 'sync.title' | t }}</h2>
        <p class="muted">{{ 'sync.subtitle' | t }}</p>
      </div>
      <div class="sync-rows glass">
        @for (row of rows(); track row.account.id) {
          <div class="sync-row">
            <span class="orb" [style.--c]="row.account.color" aria-hidden="true">{{ row.account.label.charAt(0) }}</span>
            <div class="top">
              {{ row.account.label }} · {{ row.account.kind }}
              <span class="state" [class.done]="row.progress?.stage === 'done'">{{ stateText(row.progress) }}</span>
            </div>
            <div
              class="bar"
              [class.is-live]="row.progress?.stage !== 'done'"
              role="progressbar"
              [attr.aria-label]="'sync.progress' | t: { a: row.account.label }"
              aria-valuemin="0"
              aria-valuemax="100"
              [attr.aria-valuenow]="percent(row.progress)"
            >
              <span [style.width.%]="percent(row.progress)"></span>
            </div>
          </div>
        }
      </div>
    </div>
  `,
  styles: `
    :host {
      position: absolute;
      inset: 64px 0 0 0;
      z-index: 15;
      display: flex;
      align-items: center;
      justify-content: center;
      background: radial-gradient(ellipse 55% 60% at 50% 44%, rgba(6, 10, 24, 0.9) 30%, rgba(3, 5, 12, 0.97));
      -webkit-backdrop-filter: blur(10px);
      backdrop-filter: blur(10px);
      animation: fade-in 0.45s ease;
    }
    @keyframes fade-in {
      from {
        opacity: 0;
      }
    }
    .sync-card {
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 22px;
      width: min(560px, calc(100% - 32px));
    }
    .intro {
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 4px;
      text-align: center;
    }
    h2 {
      font-size: 26px;
      letter-spacing: -0.02em;
    }
    .intro p {
      font-size: 14px;
    }
    .sync-rows {
      width: 100%;
      display: flex;
      flex-direction: column;
      gap: 16px;
      padding: 20px 22px;
      border-radius: var(--hud-radius-l);
    }
    .sync-row {
      display: grid;
      grid-template-columns: var(--hud-orb-sm) 1fr;
      gap: 6px 12px;
      align-items: center;
    }
    .orb {
      grid-row: span 2;
      width: var(--hud-orb-sm);
      height: var(--hud-orb-sm);
      border-radius: 50%;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      color: #fff;
      font-family: var(--hud-font-ui);
      font-weight: 600;
      font-size: 11.5px;
      border: 1.5px solid color-mix(in srgb, var(--c) 70%, transparent);
      background: radial-gradient(circle at 34% 28%, color-mix(in srgb, var(--c) 42%, #0a1022), color-mix(in srgb, var(--c) 14%, #060a16) 78%);
      box-shadow: 0 0 calc(var(--hud-glow) * 16px) color-mix(in srgb, var(--c) 35%, transparent);
    }
    .top {
      display: flex;
      align-items: center;
      gap: 10px;
      font-size: 14px;
    }
    .state {
      margin-left: auto;
      font-family: var(--hud-font-mono);
      font-size: 12px;
      color: var(--hud-text-2);
    }
    .state.done {
      color: var(--hud-accent-1);
    }
  `,
})
export class SyncOverlay {
  protected readonly sync = inject(SyncService);
  private readonly store = inject(MailStore);
  private readonly i18n = inject(I18n);

  protected readonly rows = computed(() =>
    this.store.accounts().map((account) => ({
      account,
      progress: this.sync.progress().find((p) => p.accountId === account.id),
    })),
  );

  protected percent(p: AccountSyncProgress | undefined): number {
    return Math.round((p?.fraction ?? 0) * 100);
  }

  protected stateText(p: AccountSyncProgress | undefined): string {
    switch (p?.stage ?? 'connecting') {
      case 'connecting':
        return this.i18n.t('sync.connecting');
      case 'headers':
        return this.i18n.t('sync.headers', { a: p!.fetched, b: p!.total });
      case 'scanning':
        return this.i18n.t('sync.scanning');
      case 'done':
        return this.i18n.t('sync.done');
    }
  }
}

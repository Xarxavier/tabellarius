import { ChangeDetectionStrategy, Component, inject, OnInit, signal } from '@angular/core';

import { DesktopBridge, StatsInfo } from '../desktop-bridge';

/**
 * First-run usage-statistics question for an opt-in policy (A). Not mounted while the policy is
 * on-by-default (B). To switch: set `DEFAULT_USAGE_STATS` to `false` (Rust,
 * `stats/settings.rs`) and add `<tab-stats-prompt />` to the shell. It shows only when this build
 * sends statistics and the user has not chosen yet; neither answer is preselected.
 */
@Component({
  selector: 'tab-stats-prompt',
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    @if (info(); as i) {
      @if (i.available && !i.asked) {
        <section class="glass stats-prompt" role="dialog" aria-modal="false" aria-labelledby="sp-title" aria-describedby="sp-what">
          <h2 id="sp-title">Help improve Tabellarius?</h2>
          <div id="sp-what">
            <p>If you allow it, Tabellarius sends anonymous usage statistics. Only this:</p>
            <ul>
              @for (field of i.fields; track field) {
                <li>{{ field }}</li>
              }
            </ul>
            <p>Nothing about you, your accounts or your mail. You can change this any time in Settings.</p>
          </div>
          <div class="actions">
            <button class="btn btn-ghost" type="button" (click)="answer(true)">Allow</button>
            <button class="btn btn-ghost" type="button" (click)="answer(false)">Don't allow</button>
          </div>
        </section>
      }
    }
  `,
})
export class StatsPrompt implements OnInit {
  private readonly bridge = inject(DesktopBridge);
  protected readonly info = signal<StatsInfo | null>(null);

  async ngOnInit(): Promise<void> {
    try {
      this.info.set(await this.bridge.statsInfo());
    } catch {
      this.info.set(null);
    }
  }

  protected async answer(allow: boolean): Promise<void> {
    this.info.set(await this.bridge.setStatsEnabled(allow));
  }
}

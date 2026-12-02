import { ChangeDetectionStrategy, Component, computed, inject, input, signal } from '@angular/core';
import { Badge, HudAlert, Icon } from '@tab/ui';

import { I18n, TPipe } from '../i18n';
import { FindingView } from './finding-view';
import { MailActions } from './mail-actions';
import { MailboxView } from './mailbox-view';
import { Message } from './models';
import { HidingTechnique, TECHNIQUE_LABELS } from './security';

/** Threat-scan panel of a flagged message: findings, actions and the hidden-layer reveal. */
@Component({
  selector: 'tab-security-hud',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Badge, FindingView, HudAlert, Icon, TPipe],
  template: `
    @let a = assessment();
    <tab-hud-alert role="region" titleId="sec-title" [kicker]="kicker()" [heading]="heading()" [summary]="summary()">
      <ol class="findings">
        @for (finding of a.findings; track $index) {
          <li><tab-finding [finding]="finding" [index]="$index" /></li>
        }
      </ol>
      <div class="hud-actions">
        @if (message().folder !== 'spam') {
          <button class="btn btn-warn" type="button" (click)="actions.move([message().id], 'spam')">
            <tab-icon name="spam" />{{ 'mail.hud.moveToSpam' | t }}
          </button>
        }
        <button class="btn btn-ghost" type="button" (click)="actions.report()">{{ 'mail.hud.report' | t }}</button>
        <button class="btn btn-quiet" type="button" (click)="actions.trust(message().id)">{{ 'mail.hud.trust' | t }}</button>
      </div>
      @if (a.hiddenLayers.length) {
        <details class="scan" [class.fresh]="fresh()" [open]="view.revealedId() === message().id" (toggle)="onToggle($event)">
          <summary>
            <tab-icon name="eye" />
            <span class="t">{{ 'mail.hud.reveal' | t }}<small>{{ 'mail.hud.revealHint' | t }}</small></span>
            <tab-badge class="scan-count" tone="warn">
              {{ 'mail.hud.layers' | t: { n: a.hiddenLayers.length } }}
            </tab-badge>
            <tab-icon class="chev" name="chev" />
          </summary>
          <div class="scan-body">
            <div class="scan-meta"><span>{{ 'mail.hud.scanDecoded' | t }}</span><span>{{ 'mail.hud.inertText' | t }}</span></div>
            @for (layer of a.hiddenLayers; track $index) {
              <div class="xray">
                <span class="xray-n">L{{ ($index + 1).toString().padStart(2, '0') }}</span>
                <div>
                  <span class="tag">[{{ 'mail.hud.hidden' | t }} · {{ techniqueLabel(layer.technique) }}{{ layer.wordCount ? ' · ' + ('mail.hud.words' | t: { n: layer.wordCount }) : '' }}]</span>
                  @for (s of layer.segments; track $index) {
                    @if (s.kind === 'text') {
                      {{ s.text }}
                    } @else {
                      <span class="invis" [title]="s.codePoint">{{ s.name }}</span>
                    }
                  }
                </div>
              </div>
            }
            <p>{{ 'mail.hud.inertNote' | t }}</p>
          </div>
        </details>
      }
    </tab-hud-alert>
  `,
  styleUrl: './security-hud.css',
})
export class SecurityHud {
  readonly message = input.required<Message>();
  protected readonly view = inject(MailboxView);
  private readonly i18n = inject(I18n);
  protected readonly actions = inject(MailActions);
  protected readonly fresh = signal(false);

  protected readonly assessment = computed(() => this.message().security!);
  protected readonly kicker = computed(() => {
    const a = this.assessment();
    return this.i18n.t('mail.hud.kicker', {
      verdict: this.i18n.t(a.verdict === 'suspicious' ? 'mail.badge.suspicious' : 'mail.badge.caution'),
      signals: this.i18n.t('mail.hud.signals', { n: a.findings.length }),
    });
  });
  // Built from the verdict: the assessment's own headline and summary are English from Rust.
  protected readonly heading = computed(() =>
    this.i18n.t(this.assessment().verdict === 'suspicious' ? 'mail.hud.heading.suspicious' : 'mail.hud.heading.caution'),
  );
  protected readonly summary = computed(() =>
    this.i18n.t(this.assessment().verdict === 'suspicious' ? 'mail.hud.summary.suspicious' : 'mail.hud.summary.caution'),
  );

  protected techniqueLabel(technique: HidingTechnique): string {
    return this.i18n.t(TECHNIQUE_LABELS[technique]);
  }

  protected onToggle(event: Event): void {
    const open = (event.target as HTMLDetailsElement).open;
    const id = this.message().id;
    if (open === (this.view.revealedId() === id)) return;
    this.view.setRevealed(id, open);
    // The scan sweep plays only the first time a message is revealed.
    if (open) this.fresh.set(this.view.markScanned(id));
  }
}

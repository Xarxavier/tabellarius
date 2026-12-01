import { ChangeDetectionStrategy, Component, computed, inject, input, signal } from '@angular/core';
import { Badge, HudAlert, Icon } from '@tab/ui';

import { FindingView } from './finding-view';
import { MailActions } from './mail-actions';
import { MailboxView } from './mailbox-view';
import { Message } from './models';
import { TECHNIQUE_LABELS } from './security';

/** Threat-scan panel of a flagged message: findings, actions and the hidden-layer reveal. */
@Component({
  selector: 'tab-security-hud',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Badge, FindingView, HudAlert, Icon],
  template: `
    @let a = assessment();
    <tab-hud-alert role="region" titleId="sec-title" [kicker]="kicker()" [heading]="a.headline" [summary]="a.summary">
      <ol class="findings">
        @for (finding of a.findings; track $index) {
          <li><tab-finding [finding]="finding" [index]="$index" /></li>
        }
      </ol>
      <div class="hud-actions">
        @if (message().folder !== 'spam') {
          <button class="btn btn-warn" type="button" (click)="actions.move([message().id], 'spam')">
            <tab-icon name="spam" />Move to Spam
          </button>
        }
        <button class="btn btn-ghost" type="button" (click)="actions.report()">Report phishing</button>
        <button class="btn btn-quiet" type="button" (click)="actions.trust(message().id)">I trust this sender</button>
      </div>
      @if (a.hiddenLayers.length) {
        <details class="scan" [class.fresh]="fresh()" [open]="view.revealedId() === message().id" (toggle)="onToggle($event)">
          <summary>
            <tab-icon name="eye" />
            <span class="t">Show what was hidden<small>Decode the layers the sender hid from view</small></span>
            <tab-badge class="scan-count" tone="warn">
              {{ a.hiddenLayers.length }} {{ a.hiddenLayers.length === 1 ? 'LAYER' : 'LAYERS' }}
            </tab-badge>
            <tab-icon class="chev" name="chev" />
          </summary>
          <div class="scan-body">
            <div class="scan-meta"><span>REVEAL SCAN · DECODED</span><span>RENDERED AS INERT TEXT</span></div>
            @for (layer of a.hiddenLayers; track $index) {
              <div class="xray">
                <span class="xray-n">L{{ ($index + 1).toString().padStart(2, '0') }}</span>
                <div>
                  <span class="tag">[hidden · {{ techniqueLabel(layer.technique) }}{{ layer.wordCount ? ' · ' + layer.wordCount + ' words' : '' }}]</span>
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
            <p>Hidden content is shown as plain text. Nothing in it can run.</p>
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
  protected readonly actions = inject(MailActions);
  protected readonly fresh = signal(false);

  protected readonly assessment = computed(() => this.message().security!);
  protected readonly kicker = computed(() => {
    const a = this.assessment();
    const n = a.findings.length;
    return `THREAT SCAN · ${a.verdict === 'suspicious' ? 'SUSPICIOUS' : 'CAUTION'} · ${n} ${n === 1 ? 'SIGNAL' : 'SIGNALS'}`;
  });

  protected techniqueLabel(technique: keyof typeof TECHNIQUE_LABELS): string {
    return TECHNIQUE_LABELS[technique];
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

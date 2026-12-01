import { ChangeDetectionStrategy, Component, input } from '@angular/core';

export type BadgeTone = 'neutral' | 'warn' | 'risk' | 'ok';

/** Small uppercase mono label: VERIFIED, SUSPICIOUS · 4, DRAFT... */
@Component({
  selector: 'tab-badge',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { '[class]': '"badge badge-" + tone()' },
  template: `<ng-content />`,
  styles: `
    :host {
      display: inline-flex;
      align-items: center;
      gap: 5px;
      font-family: var(--hud-font-mono);
      font-size: 10.5px;
      font-weight: 500;
      letter-spacing: 0.08em;
      line-height: 1;
      padding: 4px 8px;
      border-radius: var(--hud-radius-pill);
      border: 1px solid var(--hud-line-2);
      color: var(--hud-text-2);
      white-space: nowrap;
    }
    :host(.badge-warn) {
      color: var(--hud-warn-text);
      background: rgba(255, 191, 94, 0.1);
      border-color: var(--hud-warn-line);
    }
    :host(.badge-risk) {
      color: var(--hud-risk);
      background: rgba(255, 143, 128, 0.08);
      border-color: rgba(255, 143, 128, 0.4);
    }
    :host(.badge-ok) {
      color: var(--hud-accent-1);
      border-color: color-mix(in srgb, var(--hud-accent-1) 40%, transparent);
      background: color-mix(in srgb, var(--hud-accent-1) 7%, transparent);
    }
  `,
})
export class Badge {
  readonly tone = input<BadgeTone>('neutral');
}

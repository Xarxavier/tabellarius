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
      gap: 4px;
      height: 18px;
      font-family: var(--hud-font-mono);
      font-size: 9.5px;
      font-weight: 600;
      letter-spacing: 0.08em;
      line-height: 1;
      padding: 0 6px;
      border-radius: 5px;
      border: 1px solid rgba(255, 255, 255, 0.09);
      background: rgba(255, 255, 255, 0.04);
      color: var(--hud-text-2);
      white-space: nowrap;
    }
    :host ::ng-deep .ico {
      width: 11px;
      height: 11px;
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
      color: var(--hud-ok);
      background: rgba(111, 224, 184, 0.08);
      border-color: rgba(111, 224, 184, 0.32);
    }
  `,
})
export class Badge {
  readonly tone = input<BadgeTone>('neutral');
}

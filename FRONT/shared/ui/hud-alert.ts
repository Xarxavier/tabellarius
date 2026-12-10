import { ChangeDetectionStrategy, Component, input } from '@angular/core';

import { Icon, IconName } from './icon';

/**
 * Amber security panel: a kicker line (icon, "THREAT SCAN · …"), title and summary over a warm
 * gradient with a light line along the top edge. Project the findings list, actions and
 * reveal panel as content.
 */
@Component({
  selector: 'tab-hud-alert',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon],
  host: { '[attr.aria-labelledby]': 'titleId()' },
  template: `
    <div class="hud-head">
      <span class="hud-kick"><tab-icon [name]="icon()" />{{ kicker() }}</span>
      <h2 [id]="titleId()">{{ heading() }}</h2>
      <p>{{ summary() }}</p>
    </div>
    <ng-content />
  `,
  styles: `
    :host {
      display: block;
      position: relative;
      border-radius: 12px;
      border: 1px solid var(--hud-warn-line);
      overflow: hidden;
      background: linear-gradient(180deg, rgba(255, 191, 94, 0.1), rgba(255, 191, 94, 0.04));
    }
    :host::before {
      content: '';
      position: absolute;
      inset: 0 0 auto 0;
      height: 2px;
      pointer-events: none;
      background: linear-gradient(90deg, transparent, var(--hud-warn), transparent);
      opacity: 0.7;
    }
    .hud-head {
      position: relative;
      padding: 16px 18px 12px;
    }
    .hud-kick {
      display: flex;
      align-items: center;
      gap: 8px;
      font-family: var(--hud-font-mono);
      font-size: 10.5px;
      font-weight: 600;
      letter-spacing: 0.14em;
      color: var(--hud-warn);
    }
    .hud-kick ::ng-deep .ico {
      width: 14px;
      height: 14px;
      stroke-width: 2.2;
    }
    h2 {
      margin: 8px 0 4px;
      font-size: 16px;
      color: var(--hud-warn-title);
    }
    p {
      font-size: 12.5px;
      color: var(--hud-warn-text);
      opacity: 0.9;
    }
  `,
})
export class HudAlert {
  readonly kicker = input.required<string>();
  readonly heading = input.required<string>();
  readonly summary = input<string>('');
  readonly icon = input<IconName>('spam');
  readonly titleId = input('hud-title');
}

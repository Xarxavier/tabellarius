import { ChangeDetectionStrategy, Component, input } from '@angular/core';

import { Icon, IconName } from './icon';

/**
 * Amber security HUD: corner brackets, scan lines, a blinking kicker, title and summary.
 * Project the findings list, actions and reveal panel as content.
 */
@Component({
  selector: 'tab-hud-alert',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon],
  host: { '[attr.aria-labelledby]': 'titleId()' },
  template: `
    <span class="hud-c tl" aria-hidden="true"></span>
    <span class="hud-c tr" aria-hidden="true"></span>
    <span class="hud-c bl" aria-hidden="true"></span>
    <span class="hud-c br" aria-hidden="true"></span>
    <div class="hud-head">
      <span class="hud-ic" aria-hidden="true"><tab-icon [name]="icon()" /></span>
      <div>
        <span class="hud-kick"><span class="blink" aria-hidden="true"></span>{{ kicker() }}</span>
        <h2 [id]="titleId()">{{ heading() }}</h2>
        <p>{{ summary() }}</p>
      </div>
    </div>
    <ng-content />
  `,
  styles: `
    :host {
      display: block;
      position: relative;
      border-radius: var(--hud-radius-l);
      border: 1px solid var(--hud-warn-line);
      overflow: hidden;
      background:
        linear-gradient(180deg, rgba(255, 191, 94, 0.09), rgba(255, 191, 94, 0.03) 60%),
        rgba(18, 14, 10, 0.6);
      box-shadow:
        inset 0 1px 0 rgba(255, 213, 144, 0.12),
        0 0 calc(var(--hud-glow) * 34px) rgba(255, 191, 94, 0.1);
    }
    :host::before {
      content: '';
      position: absolute;
      inset: 0;
      pointer-events: none;
      opacity: 0.5;
      background: repeating-linear-gradient(180deg, rgba(255, 191, 94, 0.035) 0 1px, transparent 1px 4px);
    }
    .hud-c {
      position: absolute;
      width: 16px;
      height: 16px;
      border: 2px solid var(--hud-warn);
      pointer-events: none;
    }
    .tl {
      top: 7px;
      left: 7px;
      border-right: 0;
      border-bottom: 0;
      border-radius: 6px 0 0 0;
    }
    .tr {
      top: 7px;
      right: 7px;
      border-left: 0;
      border-bottom: 0;
      border-radius: 0 6px 0 0;
    }
    .bl {
      bottom: 7px;
      left: 7px;
      border-right: 0;
      border-top: 0;
      border-radius: 0 0 0 6px;
    }
    .br {
      bottom: 7px;
      right: 7px;
      border-left: 0;
      border-top: 0;
      border-radius: 0 0 6px 0;
    }
    .hud-head {
      position: relative;
      display: flex;
      gap: 16px;
      align-items: flex-start;
      padding: 22px 24px 14px;
    }
    .hud-ic {
      width: 40px;
      height: 40px;
      flex: none;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      color: var(--hud-warn);
      background: rgba(255, 191, 94, 0.16);
      clip-path: polygon(25% 4%, 75% 4%, 100% 50%, 75% 96%, 25% 96%, 0 50%);
    }
    .hud-ic ::ng-deep .ico {
      width: var(--hud-icon);
      height: var(--hud-icon);
    }
    .hud-kick {
      display: inline-flex;
      align-items: center;
      gap: 8px;
      font-family: var(--hud-font-mono);
      font-size: 11px;
      letter-spacing: 0.14em;
      color: var(--hud-warn-text);
    }
    .blink {
      width: 7px;
      height: 7px;
      border-radius: 50%;
      background: var(--hud-warn);
      box-shadow: 0 0 8px var(--hud-warn);
      animation: hud-blink 1.6s ease-in-out infinite;
    }
    h2 {
      font-size: 19px;
      color: var(--hud-warn-title);
      margin-top: 4px;
    }
    p {
      font-size: 14px;
      color: var(--hud-text-2);
      margin-top: 3px;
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

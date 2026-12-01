import { ChangeDetectionStrategy, Component, computed, input } from '@angular/core';
import { Icon } from '@tab/ui';

import { hue, initials } from '../mail/mail-queries';

/** Initials on a colored disc (hue derived from the name); shows a check when checked. */
@Component({
  selector: 'tab-avatar',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon],
  host: { 'aria-hidden': 'true', '[style.--h]': 'hueValue()', '[class.checked]': 'checked()' },
  template: `
    @if (checked()) {
      <tab-icon name="check" />
    } @else {
      {{ letters() }}
    }
  `,
  styles: `
    :host {
      width: var(--av-size, 40px);
      height: var(--av-size, 40px);
      flex: none;
      border-radius: 50%;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      font-family: var(--hud-font-ui);
      font-size: var(--av-font, 13.5px);
      font-weight: 600;
      color: #fff;
      background: radial-gradient(circle at 34% 28%, hsl(var(--h) 42% 34%), hsl(var(--h) 38% 20%) 80%);
      box-shadow: inset 0 0 0 1px hsl(var(--h) 60% 66% / 0.45);
    }
    :host(.checked) {
      background: var(--hud-accent-1);
      color: var(--hud-on-accent);
      box-shadow: 0 0 calc(var(--hud-glow) * 14px) color-mix(in srgb, var(--hud-accent-1) 50%, transparent);
    }
    :host(.checked) ::ng-deep .ico {
      stroke-width: 2.4;
    }
  `,
})
export class Avatar {
  readonly name = input.required<string>();
  readonly checked = input(false);
  protected readonly letters = computed(() => initials(this.name()));
  protected readonly hueValue = computed(() => hue(this.name()));
}

import { ChangeDetectionStrategy, Component, input } from '@angular/core';

/**
 * Frosted-glass surface. `edge` adds the holographic accent ring. Layout (size, radius, padding)
 * is left to the host element's own classes.
 */
@Component({
  selector: 'tab-glass-card',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'glass', '[class.edge]': 'edge()' },
  template: `<ng-content />`,
  styles: `
    :host {
      display: block;
      border-radius: var(--hud-radius-xl);
    }
  `,
})
export class GlassCard {
  readonly edge = input(false);
}

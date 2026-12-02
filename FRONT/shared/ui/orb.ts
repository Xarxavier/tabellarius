import { ChangeDetectionStrategy, Component, computed, input, output } from '@angular/core';

/**
 * Dock button shaped as a glowing orb (account scope), with optional unread count and tooltip.
 * Project the orb's face (an initial or an icon) as content.
 */
@Component({
  selector: 'tab-orb',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { '[class.is-active]': 'current()', '[style.--c]': 'color()' },
  template: `
    <button
      class="orb"
      type="button"
      [attr.data-tip]="tip() || null"
      [attr.aria-current]="current() ? 'true' : null"
      [attr.aria-label]="ariaLabel()"
      (click)="pressed.emit()"
    >
      <ng-content />
      @if (count() > 0) {
        <span class="n" aria-hidden="true">{{ count() }}</span>
      }
    </button>
  `,
  styles: `
    :host {
      position: relative;
      display: inline-flex;
    }
    :host(.is-active)::before {
      content: '';
      position: absolute;
      left: -14px;
      top: 8px;
      bottom: 8px;
      width: 3px;
      border-radius: 0 3px 3px 0;
      background: var(--c);
      box-shadow: 0 0 10px var(--c);
    }
    .orb {
      position: relative;
      width: var(--hud-orb);
      height: var(--hud-orb);
      border-radius: 50%;
      cursor: pointer;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      color: #fff;
      font-family: var(--hud-font-ui);
      font-weight: 600;
      font-size: 13.5px;
      border: 1.5px solid color-mix(in srgb, var(--c) 70%, transparent);
      background: radial-gradient(
        circle at 34% 28%,
        color-mix(in srgb, var(--c) 42%, #0a1022),
        color-mix(in srgb, var(--c) 14%, #060a16) 78%
      );
      box-shadow:
        0 0 calc(var(--hud-glow) * 16px) color-mix(in srgb, var(--c) 35%, transparent),
        inset 0 1px 0 rgba(255, 255, 255, 0.18);
      transition: box-shadow 0.2s;
    }
    .orb:hover {
      box-shadow:
        0 0 calc(var(--hud-glow) * 24px) color-mix(in srgb, var(--c) 55%, transparent),
        inset 0 1px 0 rgba(255, 255, 255, 0.22);
    }
    .orb[aria-current='true'] {
      box-shadow:
        0 0 0 3px #0b1228,
        0 0 0 5px var(--c),
        0 0 calc(var(--hud-glow) * 28px) color-mix(in srgb, var(--c) 55%, transparent);
    }
    .n {
      position: absolute;
      top: -4px;
      right: -6px;
      min-width: var(--hud-count-badge);
      height: var(--hud-count-badge);
      padding: 0 4px;
      border-radius: 8px;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      background: var(--hud-accent-1);
      color: var(--hud-on-accent);
      font-family: var(--hud-font-mono);
      font-size: 9.5px;
      font-weight: 600;
      box-shadow: 0 0 0 2px #0b1228;
    }
  `,
})
export class Orb {
  /** Any CSS color, including `var(--hud-accent-1)`. */
  readonly color = input.required<string>();
  readonly label = input.required<string>();
  readonly tip = input<string>('');
  readonly count = input(0);
  readonly current = input(false);
  /** Spoken unread count ("3 unread"); the host passes it in its UI language. */
  readonly countLabel = input<string>('');
  readonly pressed = output<void>();

  protected readonly ariaLabel = computed(() => {
    const n = this.count();
    if (n <= 0) return this.label();
    return `${this.label()}, ${this.countLabel() || `${n} unread`}`;
  });
}

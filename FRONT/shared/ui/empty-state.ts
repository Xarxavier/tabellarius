import { ChangeDetectionStrategy, Component, input } from '@angular/core';

/** Orbiting-envelope illustration with a title and a short explanation. */
@Component({
  selector: 'tab-empty-state',
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <svg class="empty-art" viewBox="0 0 150 150" aria-hidden="true">
      <g class="spin-a">
        <ellipse class="e1" cx="75" cy="75" rx="62" ry="22" transform="rotate(-20 75 75)" />
        <circle class="d1" cx="133" cy="54" r="3.5" />
      </g>
      <g class="spin-b">
        <ellipse class="e2" cx="75" cy="75" rx="50" ry="50" />
        <circle class="d2" cx="75" cy="25" r="3" />
      </g>
      <rect class="env" x="55" y="62" width="40" height="28" rx="4" />
      <path class="env" d="m56 64 19 13 19-13" fill="none" />
    </svg>
    <strong>{{ heading() }}</strong>
    <p><ng-content /></p>
  `,
  styles: `
    :host {
      flex: 1;
      display: flex;
      flex-direction: column;
      align-items: center;
      justify-content: center;
      gap: 10px;
      padding: 40px 24px;
      text-align: center;
    }
    strong {
      font-family: var(--hud-font-ui);
      font-size: 18px;
      font-weight: 600;
    }
    p {
      color: var(--hud-text-2);
      font-size: 14px;
      max-width: 28em;
      line-height: 1.55;
    }
    .empty-art {
      width: 150px;
      height: 150px;
      overflow: visible;
    }
    .e1 {
      fill: none;
      stroke: color-mix(in srgb, var(--hud-accent-1) 45%, transparent);
      stroke-width: 1.2;
    }
    .e2 {
      fill: none;
      stroke: color-mix(in srgb, var(--hud-accent-2) 40%, transparent);
      stroke-width: 1.2;
      stroke-dasharray: 2 6;
    }
    .env {
      fill: rgba(10, 16, 32, 0.8);
      stroke: var(--hud-text-2);
      stroke-width: 1.5;
      stroke-linejoin: round;
    }
    .spin-a {
      transform-box: view-box;
      transform-origin: 75px 75px;
      animation: hud-spin 14s linear infinite;
    }
    .spin-b {
      transform-box: view-box;
      transform-origin: 75px 75px;
      animation: hud-spin 22s linear infinite reverse;
    }
    .d1 {
      fill: var(--hud-accent-1);
      filter: drop-shadow(0 0 calc(var(--hud-glow) * 6px) var(--hud-accent-1));
    }
    .d2 {
      fill: var(--hud-accent-2);
      filter: drop-shadow(0 0 calc(var(--hud-glow) * 6px) var(--hud-accent-2));
    }
  `,
})
export class EmptyState {
  readonly heading = input.required<string>();
}

import { ChangeDetectionStrategy, Component, DestroyRef, inject, Injectable, signal } from '@angular/core';

import { Icon } from './icon';
import { UI_TEXT } from './ui-text';

export interface Toast {
  readonly id: number;
  readonly message: string;
  /** When set, the toast offers "Undo", which runs this once and dismisses the toast. */
  readonly undo?: () => void;
}

/** How long a toast stays up. */
export const TOAST_LIFETIME_MS = 6000;

@Injectable({ providedIn: 'root' })
export class ToastService {
  private nextId = 1;
  private readonly timers = new Map<number, ReturnType<typeof setTimeout>>();
  private readonly list = signal<readonly Toast[]>([]);
  readonly toasts = this.list.asReadonly();

  show(message: string, undo?: () => void): number {
    const id = this.nextId++;
    this.list.update((toasts) => [...toasts, { id, message, undo }]);
    this.timers.set(
      id,
      setTimeout(() => this.dismiss(id), TOAST_LIFETIME_MS),
    );
    return id;
  }

  dismiss(id: number): void {
    clearTimeout(this.timers.get(id));
    this.timers.delete(id);
    this.list.update((toasts) => toasts.filter((t) => t.id !== id));
  }

  undo(id: number): void {
    const toast = this.list().find((t) => t.id === id);
    this.dismiss(id);
    toast?.undo?.();
  }

  clear(): void {
    for (const id of [...this.timers.keys()]) this.dismiss(id);
  }
}

/** Renders the toast stack (bottom centre). Place once in the shell. */
@Component({
  selector: 'tab-toast-host',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon],
  host: { role: 'status', 'aria-live': 'polite' },
  template: `
    @for (toast of service.toasts(); track toast.id) {
      <div class="toast">
        <span>{{ toast.message }}</span>
        @if (toast.undo) {
          <button class="btn btn-quiet undo" type="button" (click)="service.undo(toast.id)">{{ text().undo }}</button>
        }
        <button class="icon-btn" type="button" [attr.aria-label]="text().dismiss" (click)="service.dismiss(toast.id)">
          <tab-icon name="x" size="ico-sm" />
        </button>
      </div>
    }
  `,
  styles: `
    :host {
      position: absolute;
      left: 50%;
      bottom: 26px;
      transform: translateX(-50%);
      z-index: 45;
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 8px;
      pointer-events: none;
    }
    .toast {
      pointer-events: auto;
      display: flex;
      align-items: center;
      gap: 10px;
      padding: 6px 6px 6px 18px;
      border-radius: var(--hud-radius-pill);
      white-space: nowrap;
      font-size: 14px;
      background: rgba(18, 26, 48, 0.96);
      border: 1px solid var(--hud-line-2);
      -webkit-backdrop-filter: blur(16px);
      backdrop-filter: blur(16px);
      box-shadow:
        0 18px 44px rgba(0, 0, 0, 0.55),
        0 0 calc(var(--hud-glow) * 20px) color-mix(in srgb, var(--hud-accent-1) 10%, transparent);
      animation: toast-in 0.22s ease-out;
    }
    .btn {
      min-height: 32px;
      padding: 0 12px;
      border-radius: var(--hud-radius-pill);
    }
    .undo {
      color: var(--hud-accent-1);
      font-weight: 600;
    }
    .icon-btn {
      border-radius: var(--hud-radius-pill);
      width: 32px;
      height: 32px;
    }
    @keyframes toast-in {
      from {
        transform: translateY(10px);
        opacity: 0;
      }
    }
  `,
})
export class ToastHost {
  protected readonly service = inject(ToastService);
  protected readonly text = inject(UI_TEXT);

  constructor() {
    inject(DestroyRef).onDestroy(() => this.service.clear());
  }
}

import {
  afterNextRender,
  ChangeDetectionStrategy,
  Component,
  ElementRef,
  inject,
  output,
  signal,
  viewChild,
} from '@angular/core';
import { Icon, ToastService } from '@tab/ui';

import { I18n, TPipe } from '../i18n';
import { Vault } from './vault';

/** App lock overlay: hides the app until the user unlocks it. */
@Component({
  selector: 'tab-lock-screen',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, TPipe],
  template: `
    <form class="glass edge" (submit)="unlock($event)">
      <div class="lock-ring" aria-hidden="true"><tab-icon name="lock" /></div>
      <h2>{{ 'vault.locked' | t }}</h2>
      <p class="muted">{{ 'vault.prompt' | t }}</p>
      <label class="sr-only" for="lock-pass">{{ 'vault.password' | t }}</label>
      <div class="input">
        <input
          #pass
          id="lock-pass"
          type="password"
          [placeholder]="'vault.password' | t"
          autocomplete="current-password"
          aria-describedby="lock-err"
          [attr.aria-invalid]="error() ? 'true' : null"
          (input)="error.set(null)"
        />
      </div>
      <span class="err" id="lock-err" [hidden]="!error()">{{ error() }}</span>
      <button class="btn btn-primary btn-lg" type="submit" [disabled]="busy()">
        {{ 'vault.unlock' | t }}
      </button>
    </form>
  `,
  styles: `
    :host {
      position: absolute;
      inset: 64px 0 0 0;
      z-index: 25;
      display: flex;
      align-items: center;
      justify-content: center;
      background: radial-gradient(
        ellipse 60% 60% at 50% 45%,
        rgba(6, 10, 24, 0.92),
        rgba(3, 5, 12, 0.98)
      );
      -webkit-backdrop-filter: blur(16px);
      backdrop-filter: blur(16px);
    }
    form {
      width: min(420px, calc(100% - 32px));
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 16px;
      text-align: center;
      padding: 34px 32px 30px;
      border-radius: 26px;
    }
    h2 {
      font-size: 24px;
    }
    p {
      font-size: 14px;
      line-height: 1.55;
    }
    .lock-ring {
      position: relative;
      width: 120px;
      height: 120px;
      display: flex;
      align-items: center;
      justify-content: center;
      color: var(--hud-accent-1);
      --icon-size: 34px;
    }
    .lock-ring::before,
    .lock-ring::after {
      content: '';
      position: absolute;
      border-radius: 50%;
    }
    .lock-ring::before {
      inset: 0;
      border: 2px solid transparent;
      border-top-color: var(--hud-accent-1);
      border-right-color: color-mix(in srgb, var(--hud-accent-1) 30%, transparent);
      animation: hud-spin 3s linear infinite;
    }
    .lock-ring::after {
      inset: 14px;
      border: 1px dashed color-mix(in srgb, var(--hud-accent-2) 55%, transparent);
      animation: hud-spin 9s linear infinite reverse;
    }
    .lock-ring ::ng-deep svg {
      width: 34px;
      height: 34px;
      filter: drop-shadow(0 0 calc(var(--hud-glow) * 10px) var(--hud-accent-1));
    }
    .input {
      display: flex;
      width: 100%;
      height: 50px;
      padding: 0 16px;
      border-radius: 14px;
      background: rgba(4, 8, 18, 0.75);
      border: 1px solid var(--hud-line-2);
    }
    .input:focus-within {
      border-color: var(--hud-accent-1);
    }
    input {
      flex: 1;
      background: transparent;
      border: 0;
      color: var(--hud-text);
    }
    input:focus {
      outline: none;
    }
    input::placeholder {
      color: var(--hud-text-3);
    }
    .err {
      color: var(--hud-risk);
      font-size: 13px;
    }
    .btn {
      width: 100%;
    }
  `,
})
export class LockScreen {
  private readonly vault = inject(Vault);
  private readonly toasts = inject(ToastService);
  private readonly i18n = inject(I18n);
  private readonly pass = viewChild.required<ElementRef<HTMLInputElement>>('pass');
  protected readonly error = signal<string | null>(null);
  protected readonly busy = signal(false);
  readonly unlocked = output<void>();

  constructor() {
    afterNextRender(() => this.pass().nativeElement.focus());
  }

  protected async unlock(event: Event): Promise<void> {
    event.preventDefault();
    const input = this.pass().nativeElement;
    if (!input.value) {
      this.error.set(this.i18n.t('vault.empty'));
      input.focus();
      return;
    }
    this.busy.set(true);
    const ok = await this.vault.unlock(input.value);
    this.busy.set(false);
    input.value = '';
    if (!ok) {
      this.error.set(this.i18n.t('vault.wrong'));
      input.focus();
      return;
    }
    this.toasts.show(this.i18n.t('toast.vaultUnlocked'));
    this.unlocked.emit();
  }
}

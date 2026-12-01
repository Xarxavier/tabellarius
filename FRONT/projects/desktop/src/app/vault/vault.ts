import { Injectable, Signal, signal } from '@angular/core';

export type VaultState = 'locked' | 'unlocked';

/**
 * Encrypted credential vault port. The real implementation lives on the Rust side (passphrase
 * derived key, OS-protected storage) and is reached through Tauri commands.
 */
export abstract class Vault {
  abstract readonly state: Signal<VaultState>;
  /** Resolves `false` when the passphrase is wrong. */
  abstract unlock(passphrase: string): Promise<boolean>;
  abstract lock(): void;
}

/** Demo vault: starts unlocked, accepts any non-empty passphrase. */
@Injectable()
export class InMemoryVault extends Vault {
  private readonly current = signal<VaultState>('unlocked');
  readonly state = this.current.asReadonly();

  async unlock(passphrase: string): Promise<boolean> {
    if (!passphrase) return false;
    this.current.set('unlocked');
    return true;
  }

  lock(): void {
    this.current.set('locked');
  }
}

import { Injectable, Signal, signal } from '@angular/core';

export type VaultState = 'locked' | 'unlocked';

/**
 * App lock port: while locked the shell hides Tabellarius behind the lock screen. It protects no
 * data by itself; account passwords and sign-in tokens live in the Windows Credential Manager of
 * the signed-in Windows user, handled on the Rust side.
 */
export abstract class Vault {
  abstract readonly state: Signal<VaultState>;
  /** Resolves `false` when the password is wrong. */
  abstract unlock(password: string): Promise<boolean>;
  abstract lock(): void;
}

/** In-memory app lock: starts unlocked, accepts any non-empty password. */
@Injectable()
export class InMemoryVault extends Vault {
  private readonly current = signal<VaultState>('unlocked');
  readonly state = this.current.asReadonly();

  async unlock(password: string): Promise<boolean> {
    if (!password) return false;
    this.current.set('unlocked');
    return true;
  }

  lock(): void {
    this.current.set('locked');
  }
}

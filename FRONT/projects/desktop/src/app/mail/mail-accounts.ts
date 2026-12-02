import { inject, Injectable } from '@angular/core';

import { TauriBridge, Unlisten } from '../tauri-bridge';
import { AccountDto, accountFromDto, ImapAccountInput, MailCapabilities, MicrosoftSignIn, WindowsAccountDto } from './mail-dto';
import { MailStore } from './mail-store';
import { Account } from './models';

/** Event emitted when a Windows sign-in falls back to the browser. */
export const SIGN_IN_FALLBACK_EVENT = 'mail://sign-in-fallback';

/** Adding and removing mail accounts (desktop side), then refreshing the mailbox. */
@Injectable({ providedIn: 'root' })
export class MailAccounts {
  private readonly bridge = inject(TauriBridge);
  private readonly store = inject(MailStore);

  capabilities(): Promise<MailCapabilities> {
    return this.bridge.invoke<MailCapabilities>('mail_capabilities');
  }

  /** Tests the login first (may take seconds); rejects with the reason when it fails. */
  async addImap(input: ImapAccountInput): Promise<Account> {
    const dto = await this.bridge.invoke<AccountDto>('mail_add_imap_account', { input });
    await this.store.reload();
    return accountFromDto(dto);
  }

  /** Microsoft accounts connected to Windows (empty when Windows sign-in is unavailable). */
  windowsAccounts(): Promise<WindowsAccountDto[]> {
    return this.bridge.invoke<WindowsAccountDto[]>('mail_windows_accounts');
  }

  /**
   * Signs in to Microsoft in the system browser, or through Windows (silently when it can, else
   * with the Windows dialog); resolves when the user has finished signing in.
   */
  async addMicrosoft(how: MicrosoftSignIn = { kind: 'browser' }): Promise<Account> {
    const args =
      how.kind === 'windows'
        ? { windowsAccountId: how.accountId }
        : how.kind === 'windowsPicker'
          ? { windowsPicker: true }
          : undefined;
    const dto = await this.bridge.invoke<AccountDto>('mail_add_microsoft_account', args);
    await this.store.reload();
    return accountFromDto(dto);
  }

  /** Windows could not sign the account in; the sign-in continues in the browser. */
  onSignInFallback(handler: () => void): Promise<Unlisten> {
    return this.bridge.listen<void>(SIGN_IN_FALLBACK_EVENT, () => handler());
  }

  cancelSignIn(): Promise<void> {
    return this.bridge.invoke<void>('mail_cancel_sign_in');
  }

  async remove(accountId: string): Promise<void> {
    await this.bridge.invoke<void>('mail_remove_account', { accountId });
    await this.store.reload();
  }
}

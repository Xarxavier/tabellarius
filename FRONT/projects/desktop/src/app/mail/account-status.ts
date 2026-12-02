import { BadgeTone } from '@tab/ui';

import type { I18n, MessageKey } from '../i18n';
import { Account } from './models';

const STATUS_KEYS: Record<NonNullable<Account['status']>, MessageKey> = {
  connected: 'mail.accounts.status.connected',
  signInRequired: 'mail.accounts.status.signInRequired',
  error: 'mail.accounts.status.error',
};

const ENGLISH: Record<NonNullable<Account['status']>, string> = {
  connected: 'CONNECTED',
  signInRequired: 'SIGN IN AGAIN',
  error: 'ERROR',
};

const TONES: Record<NonNullable<Account['status']>, BadgeTone> = {
  connected: 'ok',
  signInRequired: 'warn',
  error: 'risk',
};

/**
 * Badge for an account's connection state (Settings and the add-account flow). With `i18n` the
 * text is in the active language (call it from a template or `computed`); without, English.
 */
export function accountBadge(
  account: Account,
  i18n?: I18n,
): { readonly tone: BadgeTone; readonly key: MessageKey; readonly text: string } {
  const status = account.status ?? 'connected';
  const key = STATUS_KEYS[status];
  return { tone: TONES[status], key, text: i18n ? i18n.t(key) : ENGLISH[status] };
}

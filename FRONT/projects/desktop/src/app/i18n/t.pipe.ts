import { inject, Pipe, PipeTransform } from '@angular/core';

import type { MessageKey } from './en';
import { I18n, MessageParams } from './i18n';

/**
 * `{{ 'shell.syncNow' | t }}`, `{{ 'mail.list.count' | t: { n: total } }}`. Impure so a language
 * switch re-renders it (the lookup is a map read; the signal read also marks OnPush views dirty).
 */
@Pipe({ name: 't', pure: false })
export class TPipe implements PipeTransform {
  private readonly i18n = inject(I18n);

  transform(key: MessageKey, params?: MessageParams): string {
    return this.i18n.t(key, params);
  }
}

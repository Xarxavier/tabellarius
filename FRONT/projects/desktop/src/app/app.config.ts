import { ApplicationConfig, provideBrowserGlobalErrorListeners } from '@angular/core';

import { CalendarStore } from './calendar/calendar-store';
import { InMemoryCalendarStore } from './calendar/in-memory-calendar-store';
import { InMemoryMailStore } from './mail/in-memory-mail-store';
import { MailStore } from './mail/mail-store';
import { InMemoryVault, Vault } from './vault/vault';

export const appConfig: ApplicationConfig = {
  providers: [
    provideBrowserGlobalErrorListeners(),
    // Demo adapters. The sync engine and the encrypted vault replace these behind the same ports.
    { provide: MailStore, useClass: InMemoryMailStore },
    { provide: Vault, useClass: InMemoryVault },
    { provide: CalendarStore, useClass: InMemoryCalendarStore },
  ],
};

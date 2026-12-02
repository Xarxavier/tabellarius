import { ApplicationConfig, provideBrowserGlobalErrorListeners } from '@angular/core';

import { CalendarStore } from './calendar/calendar-store';
import { TauriCalendarStore } from './calendar/tauri-calendar-store';
import { provideUiText } from './i18n/ui-text';
import { MailStore } from './mail/mail-store';
import { TauriMailStore } from './mail/tauri-mail-store';
import { InMemoryVault, Vault } from './vault/vault';

export const appConfig: ApplicationConfig = {
  providers: [
    provideBrowserGlobalErrorListeners(),
    // Shared components (palette, toasts) follow the UI language.
    provideUiText(),
    // Mail and calendar come from the desktop side (Tauri commands); outside it they are empty.
    { provide: MailStore, useClass: TauriMailStore },
    { provide: CalendarStore, useClass: TauriCalendarStore },
    // App lock only (hides the UI); credentials are kept by the Windows Credential Manager.
    { provide: Vault, useClass: InMemoryVault },
  ],
};

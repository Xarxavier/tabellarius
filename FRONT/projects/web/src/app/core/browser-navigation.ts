import { Injectable } from '@angular/core';

/** Full-page navigations (sign-in and sign-out leave the SPA). Replaced in tests. */
@Injectable({ providedIn: 'root' })
export class BrowserNavigation {
  assign(url: string): void {
    window.location.assign(url);
  }
}

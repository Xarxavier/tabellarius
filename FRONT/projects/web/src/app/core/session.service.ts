import { HttpClient, HttpErrorResponse } from '@angular/common/http';
import { computed, inject, Injectable, signal } from '@angular/core';
import { firstValueFrom } from 'rxjs';

/** `Me` in docs/ARCHITECTURE.md. */
export interface Me {
  id: string;
  email: string | null;
  emailVerified: boolean;
  displayName: string | null;
  createdAt: string;
}

interface LogoutResponse {
  logoutUrl: string | null;
}

/**
 * The signed-in user. Sessions are server-side (HttpOnly cookie); the `XSRF-TOKEN` cookie is
 * echoed automatically by HttpClient as `X-XSRF-TOKEN` on the sign-out POST.
 */
@Injectable({ providedIn: 'root' })
export class SessionService {
  private readonly http = inject(HttpClient);

  /** `undefined` while unknown, `null` when signed out. */
  readonly me = signal<Me | null | undefined>(undefined);
  readonly signedIn = computed(() => !!this.me());

  async refresh(): Promise<Me | null> {
    try {
      const me = await firstValueFrom(this.http.get<Me>('/api/me'));
      this.me.set(me);
      return me;
    } catch (error) {
      this.me.set(null);
      if (error instanceof HttpErrorResponse && error.status === 401) {
        return null;
      }
      throw error;
    }
  }

  /** Ends the local session; returns where to go to end the provider session too. */
  async signOut(): Promise<string> {
    const response = await firstValueFrom(this.http.post<LogoutResponse>('/auth/logout', null));
    this.me.set(null);
    return response.logoutUrl ?? '/';
  }

  signInUrl(returnUrl = '/app'): string {
    return `/auth/login?returnUrl=${encodeURIComponent(returnUrl)}`;
  }
}

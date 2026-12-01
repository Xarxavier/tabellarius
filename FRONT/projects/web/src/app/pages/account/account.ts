import { DatePipe } from '@angular/common';
import { Component, inject, OnInit, signal } from '@angular/core';
import { RouterLink } from '@angular/router';

import { BrowserNavigation } from '../../core/browser-navigation';
import { errorMessage } from '../../core/error-messages';
import { SessionService } from '../../core/session.service';

/** The signed-in panel: who you are, and sign out. */
@Component({
  selector: 'tab-account',
  imports: [DatePipe, RouterLink],
  styleUrl: './account.css',
  template: `
    <section class="container page" aria-labelledby="account-title">
      <h1 id="account-title">Your account</h1>

      @if (error(); as message) {
        <p class="alert alert-error" role="alert">{{ message }}</p>
      }

      @if (session.me(); as me) {
        <div class="card">
          <dl>
            <dt>Name</dt>
            <dd>{{ me.displayName ?? '—' }}</dd>
            <dt>Email</dt>
            <dd>
              {{ me.email ?? '—' }}
              @if (me.email && me.emailVerified) {
                <span class="badge">verified</span>
              }
            </dd>
            <dt>Member since</dt>
            <dd>{{ me.createdAt | date: 'longDate' }}</dd>
          </dl>
          <div class="actions">
            <a class="btn btn-primary" routerLink="/download">Download for Windows</a>
            <button class="btn" type="button" (click)="signOut()" [disabled]="busy()">
              Sign out
            </button>
          </div>
        </div>
      } @else if (!error()) {
        <p aria-live="polite">Loading your account&hellip;</p>
      }
    </section>
  `,
})
export class Account implements OnInit {
  protected readonly session = inject(SessionService);
  private readonly navigation = inject(BrowserNavigation);
  protected readonly busy = signal(false);
  protected readonly error = signal<string | null>(null);

  async ngOnInit(): Promise<void> {
    try {
      const me = await this.session.refresh();
      if (!me) this.navigation.assign(this.session.signInUrl('/app'));
    } catch {
      this.error.set(errorMessage('tabGeneralError'));
    }
  }

  protected async signOut(): Promise<void> {
    this.busy.set(true);
    try {
      this.navigation.assign(await this.session.signOut());
    } catch {
      this.busy.set(false);
      this.error.set(errorMessage('tabCsrfTokenInvalid'));
    }
  }
}

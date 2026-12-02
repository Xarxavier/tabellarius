import { Component, inject, OnInit } from '@angular/core';
import { RouterLink, RouterOutlet } from '@angular/router';

import { site } from './content/site';
import { SessionService } from './core/session.service';

@Component({
  selector: 'tab-root',
  imports: [RouterOutlet, RouterLink],
  styleUrl: './app.css',
  template: `
    <a class="skip-link" href="#main">Skip to content</a>
    <header class="site-header">
      <div class="container bar">
        <a class="brand" routerLink="/" [attr.aria-label]="site.name + ' home'">{{ site.name }}</a>
        <nav aria-label="Main">
          <ul>
            <li class="hide-sm"><a routerLink="/" fragment="features">Features</a></li>
            <li class="hide-sm"><a routerLink="/" fragment="security">Security</a></li>
            <li><a routerLink="/download">Download</a></li>
            <li>
              @if (session.signedIn()) {
                <a class="btn" routerLink="/app">Your account</a>
              } @else {
                <a class="btn" [href]="session.signInUrl()">Sign in</a>
              }
            </li>
          </ul>
        </nav>
      </div>
    </header>
    <main id="main" tabindex="-1">
      <router-outlet />
    </main>
    <footer class="site-footer">
      <div class="container cols">
        <p>
          <strong>{{ site.name }}</strong> is free and open-source software under the
          {{ site.license }} license.
        </p>
        <nav aria-label="Footer">
          <ul>
            <li><a [href]="site.repositoryUrl" rel="noopener">Source code</a></li>
            <li><a routerLink="/download">Download</a></li>
            <li><a routerLink="/privacy">Privacy</a></li>
          </ul>
        </nav>
      </div>
    </footer>
  `,
})
export class App implements OnInit {
  protected readonly site = site;
  protected readonly session = inject(SessionService);

  ngOnInit(): void {
    // Only decides the header button; failures just leave "Sign in".
    this.session.refresh().catch(() => undefined);
  }
}

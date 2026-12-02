import { DOCUMENT } from '@angular/common';
import { Component, computed, inject, input } from '@angular/core';
import { RouterLink } from '@angular/router';

import { features, securityPoints, site } from '../../content/site';
import { installCommand } from '../../core/downloads.service';
import { errorMessage } from '../../core/error-messages';
import { SessionService } from '../../core/session.service';

@Component({
  selector: 'tab-landing',
  imports: [RouterLink],
  styleUrl: './landing.css',
  template: `
    <section class="hero" aria-labelledby="hero-title">
      <div class="container">
        @if (authErrorMessage(); as message) {
          <p class="alert alert-error" role="alert">{{ message }}</p>
        }
        <p class="eyebrow">Free &middot; Open source &middot; Windows</p>
        <h1 id="hero-title">{{ site.tagline }}</h1>
        <p class="lead">
          {{ site.name }} is a desktop mail client that replaces Outlook with one goal: read your
          mail safely. Read-only access, phishing and hidden-content detection, and an encrypted
          vault for your credentials &mdash; with sanitized mail ready for your assistant.
        </p>
        <div class="actions">
          <a class="btn btn-primary" routerLink="/download">Download for Windows</a>
          <a class="btn" [href]="site.repositoryUrl" rel="noopener">View source</a>
        </div>
        <p class="muted small install">
          Or install from PowerShell: <code>{{ installCommand }}</code>
          (<a routerLink="/download">what it does</a>)
        </p>
        <p class="muted small">
          Early development. Sign in with your platform account to follow releases:
          <a [href]="session.signInUrl()">Sign in</a>.
        </p>
      </div>
    </section>

    <section id="features" class="section" aria-labelledby="features-title">
      <div class="container">
        <h2 id="features-title">What it does</h2>
        <ul class="grid">
          @for (feature of features; track feature.title) {
            <li class="card">
              <h3>{{ feature.title }}</h3>
              <p class="muted">{{ feature.body }}</p>
            </li>
          }
        </ul>
      </div>
    </section>

    <section id="security" class="section alt" aria-labelledby="security-title">
      <div class="container">
        <h2 id="security-title">Security first</h2>
        <ul class="grid">
          @for (point of securityPoints; track point.title) {
            <li>
              <h3>{{ point.title }}</h3>
              <p class="muted">{{ point.body }}</p>
            </li>
          }
        </ul>
      </div>
    </section>

    <section id="open-source" class="section" aria-labelledby="oss-title">
      <div class="container card oss">
        <div>
          <h2 id="oss-title">Open source, free forever</h2>
          <p class="muted">
            The desktop app and this website live in one public repository under the
            {{ site.license }} license. Read the code, build it yourself, or help shape it.
          </p>
        </div>
        <div class="actions">
          <a class="btn btn-primary" routerLink="/download">Download for Windows</a>
          <a class="btn" [href]="site.repositoryUrl" rel="noopener">View source</a>
        </div>
      </div>
    </section>
  `,
})
export class Landing {
  protected readonly site = site;
  protected readonly features = features;
  protected readonly securityPoints = securityPoints;
  protected readonly session = inject(SessionService);
  protected readonly installCommand = installCommand(inject(DOCUMENT).location.origin);

  /** `?authError=tab...` set by the server when a sign-in fails. */
  readonly authError = input<string | undefined>();
  protected readonly authErrorMessage = computed(() => {
    const code = this.authError();
    return code ? errorMessage(code) : null;
  });
}

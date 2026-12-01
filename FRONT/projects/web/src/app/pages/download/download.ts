import { DatePipe } from '@angular/common';
import { Component, inject, OnInit, signal } from '@angular/core';

import { site } from '../../content/site';
import { DesktopRelease, DownloadsService } from '../../core/downloads.service';

type State =
  | { kind: 'loading' }
  | { kind: 'ready'; release: DesktopRelease }
  | { kind: 'unavailable' }
  | { kind: 'error' };

@Component({
  selector: 'tab-download',
  imports: [DatePipe],
  styleUrl: './download.css',
  template: `
    <section class="container page" aria-labelledby="download-title">
      <h1 id="download-title">Download {{ site.name }}</h1>
      <p class="muted">Free and open source. Windows 10 and 11, 64-bit.</p>

      @switch (state().kind) {
        @case ('loading') {
          <p aria-live="polite">Looking for the latest release&hellip;</p>
        }
        @case ('ready') {
          @if (release(); as release) {
            <div class="card">
              <a class="btn btn-primary" [href]="release.url" download>
                Download for Windows
              </a>
              <dl>
                <dt>Version</dt>
                <dd>{{ release.version }}</dd>
                <dt>Published</dt>
                <dd>{{ release.publishedAt | date: 'longDate' }}</dd>
                <dt>File</dt>
                <dd>{{ release.fileName }}</dd>
                <dt>SHA-256</dt>
                <dd><code>{{ release.sha256 }}</code></dd>
              </dl>
              <p class="muted small">
                Verify the checksum before installing:
                <code>Get-FileHash .\\{{ release.fileName }}</code>
              </p>
            </div>
          }
        }
        @case ('unavailable') {
          <div class="card">
            <button class="btn btn-primary" type="button" disabled>Download for Windows</button>
            <p class="muted">The first Windows build is not published yet. Check back soon.</p>
          </div>
        }
        @case ('error') {
          <p class="alert alert-error" role="alert">
            The download information could not be loaded. Please try again later.
          </p>
        }
      }

      <h2>Prefer to build it yourself?</h2>
      <p>
        Everything is in the public repository, under the {{ site.license }} license.
        <a [href]="site.repositoryUrl" rel="noopener">View source</a>.
      </p>
    </section>
  `,
})
export class Download implements OnInit {
  protected readonly site = site;
  private readonly downloads = inject(DownloadsService);
  protected readonly state = signal<State>({ kind: 'loading' });

  protected release(): DesktopRelease | null {
    const state = this.state();
    return state.kind === 'ready' ? state.release : null;
  }

  async ngOnInit(): Promise<void> {
    try {
      const release = await this.downloads.latestWindowsRelease();
      this.state.set(release ? { kind: 'ready', release } : { kind: 'unavailable' });
    } catch {
      this.state.set({ kind: 'error' });
    }
  }
}

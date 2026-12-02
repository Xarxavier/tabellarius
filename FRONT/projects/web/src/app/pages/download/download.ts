import { DatePipe, DOCUMENT } from '@angular/common';
import { Component, inject, OnInit, signal } from '@angular/core';

import { site } from '../../content/site';
import { DesktopRelease, DownloadsService, installCommand } from '../../core/downloads.service';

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
              <h2 class="card-title">Install with PowerShell (recommended)</h2>
              <p>Open PowerShell and run:</p>
              <pre class="command"><code>{{ installCommand }}</code></pre>
              <p class="muted small">
                It downloads the build below, checks its SHA-256, installs it for your user only
                (no administrator rights), adds a Start menu shortcut and an entry in Settings
                &rsaquo; Apps. Run it again to update; add <code>-Uninstall</code> to remove it.
              </p>
              <p class="muted small">
                New unsigned builds are sometimes quarantined by Microsoft Defender by mistake, so the
                installer offers to exclude <strong>only the installed Tabellarius.exe file</strong>
                from scans (one administrator prompt for that command alone). Its folder, its data and
                every file it opens, such as mail attachments, are still scanned. Skip it with
                <code>-NoDefenderExclusion</code>.
              </p>
            </div>
            <div class="card">
              <a class="btn btn-primary" [href]="release.url" download>Download for Windows (zip)</a>
              <dl>
                <dt>Version</dt>
                <dd>{{ release.version }}</dd>
                <dt>Published</dt>
                <dd>{{ release.date | date: 'longDate' }}</dd>
                <dt>File</dt>
                <dd>{{ release.file }} ({{ megabytes(release.size) }} MB)</dd>
                <dt>SHA-256</dt>
                <dd><code>{{ release.sha256 }}</code></dd>
              </dl>
              <p class="muted small">
                Portable: unzip and run Tabellarius.exe. Verify the checksum first:
                <code>Get-FileHash .\\{{ release.file }}</code>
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
  protected readonly installCommand = installCommand(inject(DOCUMENT).location.origin);

  protected megabytes(bytes: number): string {
    return (bytes / (1024 * 1024)).toFixed(1);
  }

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

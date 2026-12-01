import { HttpClient, HttpErrorResponse } from '@angular/common/http';
import { inject, Injectable } from '@angular/core';
import { firstValueFrom } from 'rxjs';

/** `/downloads/desktop.json`, published next to the installer by the release pipeline. */
export interface DesktopRelease {
  version: string;
  fileName: string;
  url: string;
  sha256: string;
  publishedAt: string;
}

/** Only same-origin paths or https links are offered for download. */
export function isSafeDownloadUrl(url: string): boolean {
  // Browsers treat a backslash like a slash ("/\host" is protocol-relative): never accept one,
  // nor control characters or whitespace.
  if (url.includes('\\') || /[\u0000-\u001f\s]/.test(url)) return false;
  if (url.startsWith('/') && !url.startsWith('//')) return true;
  try {
    return new URL(url).protocol === 'https:';
  } catch {
    return false;
  }
}

@Injectable({ providedIn: 'root' })
export class DownloadsService {
  private readonly http = inject(HttpClient);

  /** The latest Windows release, or `null` when none is published yet. */
  async latestWindowsRelease(): Promise<DesktopRelease | null> {
    try {
      const release = await firstValueFrom(
        this.http.get<DesktopRelease>('/downloads/desktop.json'),
      );
      return release && isSafeDownloadUrl(release.url) ? release : null;
    } catch (error) {
      if (error instanceof HttpErrorResponse && error.status === 404) return null;
      throw error;
    }
  }
}

import { HttpClient, HttpErrorResponse } from '@angular/common/http';
import { inject, Injectable } from '@angular/core';
import { firstValueFrom } from 'rxjs';

/**
 * `/downloads/desktop.json`, written by `scripts/package-desktop.ps1` next to the build it
 * describes; `/install.ps1` reads the same manifest.
 */
export interface DesktopManifest {
  version: string;
  file: string;
  sha256: string;
  size: number;
  date: string;
}

/** A manifest the page can offer: the download link is always a same-origin `/downloads/` path. */
export interface DesktopRelease extends DesktopManifest {
  url: string;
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

/** The manifest's shape, checked the same way `/install.ps1` checks it. */
export function toRelease(manifest: Partial<DesktopManifest> | null): DesktopRelease | null {
  if (!manifest) return null;
  const { version, file, sha256, size, date } = manifest;
  if (
    typeof version !== 'string' ||
    !/^[0-9A-Za-z.+-]{1,64}$/.test(version) ||
    typeof file !== 'string' ||
    !/^tabellarius-[0-9A-Za-z.+-]+-win-x64\.zip$/.test(file) ||
    typeof sha256 !== 'string' ||
    !/^[0-9a-fA-F]{64}$/.test(sha256) ||
    typeof size !== 'number' ||
    !Number.isSafeInteger(size) ||
    size <= 0 ||
    typeof date !== 'string'
  ) {
    return null;
  }
  const url = `/downloads/${file}`;
  return isSafeDownloadUrl(url) ? { version, file, sha256, size, date, url } : null;
}

@Injectable({ providedIn: 'root' })
export class DownloadsService {
  private readonly http = inject(HttpClient);

  /** The latest Windows release, or `null` when none is published (or the manifest is invalid). */
  async latestWindowsRelease(): Promise<DesktopRelease | null> {
    try {
      return toRelease(await firstValueFrom(this.http.get<Partial<DesktopManifest>>('/downloads/desktop.json')));
    } catch (error) {
      if (error instanceof HttpErrorResponse && error.status === 404) return null;
      throw error;
    }
  }
}

/** The one-line PowerShell installer for this site (`GET /install.ps1`). */
export function installCommand(origin: string): string {
  return `irm ${origin}/install.ps1 | iex`;
}

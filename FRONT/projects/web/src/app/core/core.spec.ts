import { provideHttpClient } from '@angular/common/http';
import { HttpTestingController, provideHttpClientTesting } from '@angular/common/http/testing';
import { TestBed } from '@angular/core/testing';

import { DEFAULT_REPOSITORY_URL, repositoryUrl } from '../content/site';
import { DownloadsService, isSafeDownloadUrl } from './downloads.service';
import { errorMessage } from './error-messages';
import { Me, SessionService } from './session.service';

const me: Me = {
  id: '0190a4b2-0000-7000-8000-000000000001',
  email: 'ada@example.com',
  emailVerified: true,
  displayName: 'Ada Lovelace',
  createdAt: '2026-01-15T09:00:00Z',
};

describe('site', () => {
  it('falls back to the placeholder repository URL without a build-time value', () => {
    expect(repositoryUrl()).toBe(DEFAULT_REPOSITORY_URL);
  });
});

describe('errorMessage', () => {
  it('maps known codes and falls back to the general error', () => {
    expect(errorMessage('tabSignInDenied')).toBe('Sign-in was cancelled.');
    expect(errorMessage('tabSomethingNew')).toBe(errorMessage('tabGeneralError'));
    expect(errorMessage(undefined)).toBe(errorMessage('tabGeneralError'));
  });
});

describe('isSafeDownloadUrl', () => {
  it('accepts same-origin paths and https links only', () => {
    expect(isSafeDownloadUrl('/downloads/setup.exe')).toBe(true);
    expect(isSafeDownloadUrl('https://downloads.example.com/setup.exe')).toBe(true);
    expect(isSafeDownloadUrl('//evil.example.com/setup.exe')).toBe(false);
    expect(isSafeDownloadUrl('http://downloads.example.com/setup.exe')).toBe(false);
    expect(isSafeDownloadUrl('javascript:alert(1)')).toBe(false);
    expect(isSafeDownloadUrl('/\\evil.example.com/setup.exe')).toBe(false);
    expect(isSafeDownloadUrl('/downloads\\..\\setup.exe')).toBe(false);
    expect(isSafeDownloadUrl('/downloads/set up.exe')).toBe(false);
  });
});

describe('services', () => {
  let http: HttpTestingController;

  beforeEach(() => {
    TestBed.configureTestingModule({
      providers: [provideHttpClient(), provideHttpClientTesting()],
    });
    http = TestBed.inject(HttpTestingController);
  });

  afterEach(() => http.verify());

  it('loads the signed-in user', async () => {
    const session = TestBed.inject(SessionService);
    const pending = session.refresh();
    http.expectOne('/api/me').flush(me);
    expect(await pending).toEqual(me);
    expect(session.signedIn()).toBe(true);
  });

  it('treats 401 as signed out', async () => {
    const session = TestBed.inject(SessionService);
    const pending = session.refresh();
    http
      .expectOne('/api/me')
      .flush({ code: 401, message: 'tabUnauthorized' }, { status: 401, statusText: 'Unauthorized' });
    expect(await pending).toBeNull();
    expect(session.me()).toBeNull();
  });

  it('signs out with a POST and returns the provider logout URL', async () => {
    const session = TestBed.inject(SessionService);
    const pending = session.signOut();
    const request = http.expectOne('/auth/logout');
    expect(request.request.method).toBe('POST');
    request.flush({ logoutUrl: 'https://sso.example.com/logout?x=1' });
    expect(await pending).toBe('https://sso.example.com/logout?x=1');
  });

  it('signs out to the home page when the provider has no logout endpoint', async () => {
    const session = TestBed.inject(SessionService);
    const pending = session.signOut();
    http.expectOne('/auth/logout').flush({ logoutUrl: null });
    expect(await pending).toBe('/');
  });

  it('builds an encoded sign-in URL', () => {
    const session = TestBed.inject(SessionService);
    expect(session.signInUrl('/app?x=1')).toBe('/auth/login?returnUrl=%2Fapp%3Fx%3D1');
  });

  it('reports no release while none is published', async () => {
    const downloads = TestBed.inject(DownloadsService);
    const pending = downloads.latestWindowsRelease();
    http
      .expectOne('/downloads/desktop.json')
      .flush('not found', { status: 404, statusText: 'Not Found' });
    expect(await pending).toBeNull();
  });

  it('ignores a manifest that could point outside /downloads or skip the hash', async () => {
    const valid = {
      version: '0.1.0',
      file: 'tabellarius-0.1.0-win-x64.zip',
      sha256: 'a'.repeat(64),
      size: 1024,
      date: '2026-01-15T09:00:00Z',
    };
    for (const bad of [
      { ...valid, file: '../secret.zip' },
      { ...valid, file: 'https://downloads.example.com/x.zip' },
      { ...valid, file: 'tabellarius-0.1.0-win-x64.exe' },
      { ...valid, sha256: 'abc' },
      { ...valid, size: -1 },
      { ...valid, version: '1 2' },
    ]) {
      const downloads = TestBed.inject(DownloadsService);
      const pending = downloads.latestWindowsRelease();
      http.expectOne('/downloads/desktop.json').flush(bad);
      expect(await pending).toBeNull();
    }
    const pending = TestBed.inject(DownloadsService).latestWindowsRelease();
    http.expectOne('/downloads/desktop.json').flush(valid);
    expect((await pending)?.url).toBe('/downloads/tabellarius-0.1.0-win-x64.zip');
  });
});

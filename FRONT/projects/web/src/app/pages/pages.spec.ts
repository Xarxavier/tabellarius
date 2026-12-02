import { provideHttpClient } from '@angular/common/http';
import { HttpTestingController, provideHttpClientTesting } from '@angular/common/http/testing';
import { TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';

import { DEFAULT_REPOSITORY_URL } from '../content/site';
import { BrowserNavigation } from '../core/browser-navigation';
import { Account } from './account/account';
import { Download } from './download/download';
import { Landing } from './landing/landing';
import { Privacy } from './privacy/privacy';

/** Lets awaited HTTP results resolve, then renders. */
async function settle(fixture: { whenStable(): Promise<unknown>; detectChanges(): void }): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve));
  fixture.detectChanges();
  await fixture.whenStable();
}

class FakeNavigation {
  readonly visited: string[] = [];
  assign(url: string): void {
    this.visited.push(url);
  }
}

describe('pages', () => {
  let http: HttpTestingController;
  let navigation: FakeNavigation;

  beforeEach(() => {
    navigation = new FakeNavigation();
    TestBed.configureTestingModule({
      providers: [
        provideHttpClient(),
        provideHttpClientTesting(),
        provideRouter([]),
        { provide: BrowserNavigation, useValue: navigation },
      ],
    });
    http = TestBed.inject(HttpTestingController);
  });

  afterEach(() => http.verify());

  function links(root: HTMLElement): Map<string, string | null> {
    return new Map(
      Array.from(root.querySelectorAll('a')).map((a) => [a.textContent!.trim(), a.getAttribute('href')]),
    );
  }

  it('landing offers the Windows download and the source code', async () => {
    const fixture = TestBed.createComponent(Landing);
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    const found = links(root);
    expect(found.get('Download for Windows')).toBe('/download');
    expect(found.get('View source')).toBe(DEFAULT_REPOSITORY_URL);
    expect(root.querySelector('.install code')?.textContent).toBe(`irm ${location.origin}/install.ps1 | iex`);
    expect(found.get('Sign in')).toBe('/auth/login?returnUrl=%2Fapp');
    expect(root.querySelector('h1')?.textContent).toContain('Your mail, delivered safely.');
    expect(root.textContent).not.toMatch(/pricing|per month|\$\d/i);
  });

  it('landing explains a failed sign-in', async () => {
    const fixture = TestBed.createComponent(Landing);
    fixture.componentRef.setInput('authError', 'tabSignInExpired');
    await fixture.whenStable();
    const alert = (fixture.nativeElement as HTMLElement).querySelector('[role=alert]');
    expect(alert?.textContent).toContain('took too long');
  });

  it('download page shows the published release with its checksum and the installer command', async () => {
    const fixture = TestBed.createComponent(Download);
    fixture.detectChanges();
    http.expectOne('/downloads/desktop.json').flush({
      version: '0.1.0',
      file: 'tabellarius-0.1.0-win-x64.zip',
      sha256: 'f'.repeat(64),
      size: 5 * 1024 * 1024,
      date: '2026-01-15T09:00:00Z',
    });
    await settle(fixture);
    const root = fixture.nativeElement as HTMLElement;
    expect(links(root).get('Download for Windows (zip)')).toBe('/downloads/tabellarius-0.1.0-win-x64.zip');
    expect(root.textContent).toContain('f'.repeat(64));
    expect(root.querySelector('pre.command')?.textContent).toBe(`irm ${location.origin}/install.ps1 | iex`);
    expect(root.textContent).toContain('only the installed Tabellarius.exe file');
  });

  it('download page says when nothing is published yet', async () => {
    const fixture = TestBed.createComponent(Download);
    fixture.detectChanges();
    http.expectOne('/downloads/desktop.json').flush('', { status: 404, statusText: 'Not Found' });
    await settle(fixture);
    const button = (fixture.nativeElement as HTMLElement).querySelector('button');
    expect(button?.disabled).toBe(true);
    expect(fixture.nativeElement.textContent).toContain('not published yet');
  });

  it('account page shows the user and signs out through the provider', async () => {
    const fixture = TestBed.createComponent(Account);
    fixture.detectChanges();
    http.expectOne('/api/me').flush({
      id: '0190a4b2-0000-7000-8000-000000000001',
      email: 'ada@example.com',
      emailVerified: true,
      displayName: 'Ada Lovelace',
      createdAt: '2026-01-15T09:00:00Z',
    });
    await settle(fixture);
    const root = fixture.nativeElement as HTMLElement;
    expect(root.textContent).toContain('Ada Lovelace');
    expect(root.textContent).toContain('ada@example.com');

    root.querySelector('button')!.click();
    http.expectOne('/auth/logout').flush({ logoutUrl: 'https://sso.example.com/logout' });
    await settle(fixture);
    expect(navigation.visited).toEqual(['https://sso.example.com/logout']);
  });

  it('account page sends signed-out visitors to sign in', async () => {
    const fixture = TestBed.createComponent(Account);
    fixture.detectChanges();
    http.expectOne('/api/me').flush({}, { status: 401, statusText: 'Unauthorized' });
    await settle(fixture);
    expect(navigation.visited).toEqual(['/auth/login?returnUrl=%2Fapp']);
  });

  it('privacy policy shows placeholders when the operator is not configured', async () => {
    const fixture = TestBed.createComponent(Privacy);
    fixture.detectChanges();
    http.expectOne('/api/legal/operator').flush({ name: null, email: null, address: null });
    await settle(fixture);
    const root = fixture.nativeElement as HTMLElement;
    expect(root.querySelector('h1')?.textContent).toBe('Privacy policy');
    expect(root.querySelector('article')?.getAttribute('lang')).toBe('en');
    expect(root.querySelectorAll('.operator dd')).toHaveLength(3);
    for (const dd of Array.from(root.querySelectorAll('.operator dd'))) {
      expect(dd.textContent?.trim()).toBe('[operator details]');
    }
    expect(links(root).get('Leer en español')).toBe('/es/privacy');
    // The five statistics fields and the retention periods are spelled out.
    expect(root.textContent).toContain('Exactly five fields');
    expect(root.textContent).toContain('90 days');
    expect(root.textContent).toContain('13 months');
  });

  it('privacy policy in Spanish shows the configured operator', async () => {
    const fixture = TestBed.createComponent(Privacy);
    fixture.componentRef.setInput('lang', 'es');
    fixture.detectChanges();
    http
      .expectOne('/api/legal/operator')
      .flush({ name: 'Example Operator', email: 'privacy@example.com', address: null });
    await settle(fixture);
    const root = fixture.nativeElement as HTMLElement;
    expect(root.querySelector('h1')?.textContent).toBe('Política de privacidad');
    expect(root.querySelector('article')?.getAttribute('lang')).toBe('es');
    expect(root.textContent).toContain('Example Operator');
    expect(links(root).get('privacy@example.com')).toBe('mailto:privacy@example.com');
    expect(links(root).get('Read in English')).toBe('/privacy');
  });

  it('privacy policy survives an unavailable operator endpoint', async () => {
    const fixture = TestBed.createComponent(Privacy);
    fixture.detectChanges();
    http.expectOne('/api/legal/operator').flush('', { status: 503, statusText: 'Unavailable' });
    await settle(fixture);
    expect((fixture.nativeElement as HTMLElement).textContent).toContain('[operator details]');
  });
});

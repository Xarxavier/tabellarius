import { provideHttpClient } from '@angular/common/http';
import { HttpTestingController, provideHttpClientTesting } from '@angular/common/http/testing';
import { TestBed } from '@angular/core/testing';

import { BrowserNavigation } from '../../core/browser-navigation';
import { AdminStats, UsageStats } from './admin-stats';

const settle = async (fixture: { whenStable(): Promise<unknown>; detectChanges(): void }) => {
  await new Promise((resolve) => setTimeout(resolve));
  fixture.detectChanges();
  await fixture.whenStable();
};

const STATS: UsageStats = {
  activeNow: 2,
  activeSessions: 3,
  totalInstalls: 41,
  activeInstalls24h: 9,
  activeInstalls7d: 17,
  newInstalls7d: 5,
  versions: [{ version: '0.2.0', installs: 12 }, { version: '0.1.0', installs: 5 }],
  opensPerDay: Array.from({ length: 30 }, (_, i) => ({ date: `2026-11-${String(i + 1).padStart(2, '0')}`, sessions: i % 4 })),
  recentSessions: [
    { installId: '0f8fad5b', version: '0.2.0', os: 'windows', openedAt: '2026-11-30T10:00:00Z', lastSeenAt: '2026-11-30T10:30:00Z', closedAt: null, active: true, state: 'open' },
    { installId: '7c9e6679', version: '0.1.0', os: 'windows', openedAt: '2026-11-29T10:00:00Z', lastSeenAt: '2026-11-29T11:00:00Z', closedAt: '2026-11-29T11:00:00Z', active: false, state: 'closed' },
    { installId: '9b2e4bde', version: '0.1.0', os: 'windows', openedAt: '2026-11-20T10:00:00Z', lastSeenAt: '2026-11-20T10:00:00Z', closedAt: null, active: false, state: 'lost' },
  ],
};

describe('AdminStats', () => {
  let http: HttpTestingController;
  const visited: string[] = [];

  beforeEach(() => {
    visited.length = 0;
    TestBed.configureTestingModule({
      providers: [
        provideHttpClient(),
        provideHttpClientTesting(),
        { provide: BrowserNavigation, useValue: { assign: (url: string) => visited.push(url) } },
      ],
    });
    http = TestBed.inject(HttpTestingController);
  });

  it('shows installs, opens per day, versions and session states', async () => {
    const fixture = TestBed.createComponent(AdminStats);
    fixture.detectChanges();
    http.expectOne('/api/admin/stats').flush(STATS);
    await settle(fixture);
    const root = fixture.nativeElement as HTMLElement;
    const tiles = [...root.querySelectorAll('.tile')].map(
      (t) => `${t.querySelector('.n')!.textContent} ${t.querySelector('.l')!.textContent}`,
    );
    expect(tiles).toContain('41 Installs (total)');
    expect(tiles).toContain('5 New installs, last 7 days');
    expect(tiles).toContain('2 Active now');
    expect(root.querySelectorAll('rect.bar')).toHaveLength(30);
    expect(root.querySelector('#opens-title')?.textContent).toContain('43 in total');
    const states = [...root.querySelectorAll('td.state')].map((td) => td.textContent!.trim());
    expect(states[0]).toBe('● open');
    expect(states[1]).toMatch(/^closed /);
    expect(states[2]).toBe('lost (no close)');
    expect(document.querySelector('meta[name=robots]')?.getAttribute('content')).toContain('noindex');
  });

  it('says when the user is not an admin, and sends signed-out visitors to sign in', async () => {
    const forbidden = TestBed.createComponent(AdminStats);
    forbidden.detectChanges();
    http.expectOne('/api/admin/stats').flush({ message: 'tabAdminOnly' }, { status: 403, statusText: 'Forbidden' });
    await settle(forbidden);
    expect((forbidden.nativeElement as HTMLElement).textContent).toContain("You don't have access");

    const anonymous = TestBed.createComponent(AdminStats);
    anonymous.detectChanges();
    http.expectOne('/api/admin/stats').flush({}, { status: 401, statusText: 'Unauthorized' });
    await settle(anonymous);
    expect(visited).toEqual(['/auth/login?returnUrl=%2Fadmin%2Fstats']);
  });
});

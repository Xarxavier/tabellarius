import { HttpClient, HttpErrorResponse } from '@angular/common/http';
import { DatePipe } from '@angular/common';
import { Component, computed, DestroyRef, inject, OnInit, signal } from '@angular/core';
import { Meta } from '@angular/platform-browser';
import { firstValueFrom } from 'rxjs';

import { BrowserNavigation } from '../../core/browser-navigation';
import { SessionService } from '../../core/session.service';

/** `GET /api/admin/stats` (docs/ARCHITECTURE.md, "Usage statistics"). */
export interface UsageStats {
  activeNow: number;
  activeSessions: number;
  totalInstalls: number;
  activeInstalls24h: number;
  activeInstalls7d: number;
  newInstalls7d: number;
  versions: { version: string; installs: number }[];
  opensPerDay: { date: string; sessions: number }[];
  recentSessions: {
    installId: string;
    version: string;
    os: string;
    openedAt: string;
    lastSeenAt: string;
    closedAt: string | null;
    active: boolean;
    state: 'open' | 'closed' | 'lost';
  }[];
}

type State = { kind: 'loading' } | { kind: 'ready'; stats: UsageStats } | { kind: 'forbidden' } | { kind: 'error' };

export const REFRESH_MS = 60_000;
const CHART_HEIGHT = 140;

/** Admin-only usage statistics. Not linked from the site and not indexed. */
@Component({
  selector: 'tab-admin-stats',
  imports: [DatePipe],
  templateUrl: './admin-stats.html',
  styleUrl: './admin-stats.css',
})
export class AdminStats implements OnInit {
  private readonly http = inject(HttpClient);
  private readonly session = inject(SessionService);
  private readonly navigation = inject(BrowserNavigation);
  protected readonly state = signal<State>({ kind: 'loading' });
  protected readonly refreshing = signal(false);
  protected readonly updatedAt = signal<Date | null>(null);
  protected readonly chartHeight = CHART_HEIGHT;

  protected readonly stats = computed(() => {
    const s = this.state();
    return s.kind === 'ready' ? s.stats : null;
  });

  /** Bars of the opens-per-day chart, scaled to the busiest day. */
  protected readonly bars = computed(() => {
    const days = this.stats()?.opensPerDay ?? [];
    const max = Math.max(1, ...days.map((d) => d.sessions));
    return days.map((d, i) => ({
      ...d,
      x: i * 20,
      height: Math.round((d.sessions / max) * (CHART_HEIGHT - 20)),
      label: `${d.date}: ${d.sessions} ${d.sessions === 1 ? 'open' : 'opens'}`,
    }));
  });
  protected readonly totalOpens = computed(() => (this.stats()?.opensPerDay ?? []).reduce((n, d) => n + d.sessions, 0));
  protected readonly maxOpens = computed(() => Math.max(0, ...(this.stats()?.opensPerDay ?? []).map((d) => d.sessions)));

  constructor() {
    inject(Meta).updateTag({ name: 'robots', content: 'noindex, nofollow' });
    const timer = setInterval(() => void this.load(), REFRESH_MS);
    inject(DestroyRef).onDestroy(() => clearInterval(timer));
  }

  async ngOnInit(): Promise<void> {
    await this.load();
  }

  protected async load(): Promise<void> {
    this.refreshing.set(true);
    try {
      const stats = await firstValueFrom(this.http.get<UsageStats>('/api/admin/stats'));
      this.state.set({ kind: 'ready', stats });
      this.updatedAt.set(new Date());
    } catch (error) {
      if (error instanceof HttpErrorResponse && error.status === 401) {
        this.navigation.assign(this.session.signInUrl('/admin/stats'));
      } else if (error instanceof HttpErrorResponse && error.status === 403) {
        this.state.set({ kind: 'forbidden' });
      } else if (this.state().kind !== 'ready') {
        this.state.set({ kind: 'error' });
      }
    } finally {
      this.refreshing.set(false);
    }
  }
}

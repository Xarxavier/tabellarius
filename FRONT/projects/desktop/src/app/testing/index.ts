// Test-only providers: in-memory stores over demo data. Never imported by the app itself.
import { EnvironmentProviders, Provider } from '@angular/core';
import { TestBed } from '@angular/core/testing';

import { CalendarStore, DISPLAY_TIME_ZONE } from '../calendar/calendar-store';
import { CLOCK, MailStore, SYNC_DURATION_MS } from '../mail/mail-store';
import { InMemoryVault, Vault } from '../vault/vault';
import { InMemoryCalendarStore } from './in-memory-calendar-store';
import { InMemoryMailStore, MOCK_ARCHIVE_SIZE } from './in-memory-mail-store';

/** Fixed "now" for tests: a weekday afternoon, local time. */
export const TEST_NOW = new Date(2026, 10, 18, 15, 0, 0);

export function testProviders(archiveSize = 0): (Provider | EnvironmentProviders)[] {
  return [
    { provide: MailStore, useClass: InMemoryMailStore },
    { provide: Vault, useClass: InMemoryVault },
    { provide: MOCK_ARCHIVE_SIZE, useValue: archiveSize },
    { provide: SYNC_DURATION_MS, useValue: 0 },
    { provide: CLOCK, useValue: () => TEST_NOW },
    { provide: CalendarStore, useClass: InMemoryCalendarStore },
    { provide: DISPLAY_TIME_ZONE, useValue: 'Europe/Madrid' },
  ];
}

export function setUp(archiveSize = 0): MailStore {
  TestBed.configureTestingModule({ providers: testProviders(archiveSize) });
  return TestBed.inject(MailStore);
}

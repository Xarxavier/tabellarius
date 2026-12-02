import { TestBed } from '@angular/core/testing';

import { en } from '../i18n/en';
import { es } from '../i18n/es';
import { testProviders } from '../testing';
import { LockScreen } from './lock-screen';
import { Vault } from './vault';

/** The lock is an app lock only: no wording may claim it encrypts anything. */
const ENCRYPTION_CLAIM =
  /encrypt|passphrase|cifra|frase de contraseña|unrecoverable|can.t recover|recuperar/i;

const lockEntries = (catalog: Record<string, unknown>) =>
  Object.entries(catalog)
    .filter(([key]) => /vault|lock/i.test(key))
    .map(([key, text]) => [key, JSON.stringify(text)] as const);

describe('App lock wording', () => {
  for (const [language, catalog] of [
    ['en', en],
    ['es', es],
  ] as const) {
    it(`never claims encryption (${language})`, () => {
      const entries = lockEntries(catalog);
      expect(entries.length).toBeGreaterThan(5);
      for (const [key, text] of entries) expect(`${key}: ${text}`).not.toMatch(ENCRYPTION_CLAIM);
    });
  }

  it('says where account secrets really live', () => {
    expect(en['settings.vault']).toBe('App lock');
    expect(en['settings.vaultText']).toContain('Windows Credential Manager');
    expect(es['settings.vaultText']).toContain('Administrador de credenciales');
  });

  it('the rendered lock screen presents itself as an app lock', async () => {
    TestBed.configureTestingModule({ imports: [LockScreen], providers: testProviders() });
    TestBed.inject(Vault).lock();
    const fixture = TestBed.createComponent(LockScreen);
    await fixture.whenStable();
    const text = (fixture.nativeElement as HTMLElement).textContent ?? '';
    expect(text).toContain('app lock');
    expect(text).not.toMatch(ENCRYPTION_CLAIM);
  });
});

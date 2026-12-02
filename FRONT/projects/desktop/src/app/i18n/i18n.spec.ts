import { TestBed } from '@angular/core/testing';

import { en } from './en';
import { es } from './es';
import { I18n, LANGUAGE_STORAGE_KEY, OS_LOCALE } from './i18n';
import { languageFromLocale } from './language';

function create(osLocale: string | null): I18n {
  TestBed.configureTestingModule({
    providers: [{ provide: OS_LOCALE, useValue: () => Promise.resolve(osLocale) }],
  });
  return TestBed.inject(I18n);
}

/** Lets the OS-locale promise and the persistence effect run. */
async function settle(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
  TestBed.tick();
}

describe('I18n', () => {
  beforeEach(() => localStorage.removeItem(LANGUAGE_STORAGE_KEY));
  afterEach(() => {
    localStorage.removeItem(LANGUAGE_STORAGE_KEY);
    document.documentElement.lang = 'en';
  });

  it('maps locale tags: Spanish for any "es" tag, English for everything else', () => {
    expect(languageFromLocale('es-ES')).toBe('es');
    expect(languageFromLocale('es_419')).toBe('es');
    expect(languageFromLocale('ES')).toBe('es');
    expect(languageFromLocale('en-US')).toBe('en');
    expect(languageFromLocale('fr-FR')).toBe('en');
    expect(languageFromLocale('est')).toBe('en');
    expect(languageFromLocale(null)).toBe('en');
  });

  it('defaults to the OS language reported by the desktop side', async () => {
    const i18n = create('es-ES');
    await settle();
    expect(i18n.preference()).toBe('system');
    expect(i18n.language()).toBe('es');
    expect(i18n.locale()).toBe('es-ES');
    expect(i18n.t('shell.syncNow')).toBe('Sincronizar ahora');
    expect(document.documentElement.lang).toBe('es');
  });

  it('falls back to the browser language when the OS locale is unknown', async () => {
    const i18n = create(null);
    await settle();
    // jsdom reports en-US.
    expect(i18n.language()).toBe('en');
    expect(i18n.locale()).toBe('en-GB');
    expect(i18n.t('shell.syncNow')).toBe('Sync now');
  });

  it('switches at runtime, updates <html lang> and persists the choice', async () => {
    const i18n = create('en-US');
    await settle();
    i18n.setPreference('es');
    TestBed.tick();
    expect(i18n.t('settings.title')).toBe('Configuración');
    expect(document.documentElement.lang).toBe('es');
    expect(JSON.parse(localStorage.getItem(LANGUAGE_STORAGE_KEY)!)).toEqual({ preference: 'es', system: 'en' });

    // A new start reads the stored choice, whatever the OS says.
    TestBed.resetTestingModule();
    const next = create('en-US');
    await settle();
    expect(next.preference()).toBe('es');
    expect(next.language()).toBe('es');

    next.setPreference('system');
    TestBed.tick();
    expect(next.language()).toBe('en');
  });

  it('remembers the last OS language so the next start renders in it at once', async () => {
    const first = create('es-MX');
    await settle();
    expect(first.language()).toBe('es');
    TestBed.resetTestingModule();
    const next = create(null);
    expect(next.language()).toBe('es');
  });

  it('ignores corrupt stored values', () => {
    localStorage.setItem(LANGUAGE_STORAGE_KEY, '{"preference":"de"');
    expect(create(null).preference()).toBe('system');
  });

  it('picks plural forms per language and formats numbers for the locale', async () => {
    const i18n = create('en-GB');
    await settle();
    expect(i18n.t('palette.draftsHint', { n: 1 })).toBe('1 draft');
    expect(i18n.t('palette.draftsHint', { n: 2 })).toBe('2 drafts');
    expect(i18n.t('palette.draftsHint', { n: 0 })).toBe('0 drafts');
    expect(i18n.t('sync.headers', { a: 12345, b: 20000 })).toBe('Headers · 12,345 / 20,000');
    i18n.setPreference('es');
    expect(i18n.t('palette.draftsHint', { n: 1 })).toBe('1 borrador');
    expect(i18n.t('palette.draftsHint', { n: 5 })).toBe('5 borradores');
    expect(i18n.t('sync.headers', { a: 12345, b: 20000 })).toBe('Encabezados · 12.345 / 20.000');
  });

  it('leaves unknown placeholders visible and splits rich messages into text and slots', async () => {
    const i18n = create('en-GB');
    await settle();
    expect(i18n.t('palette.goTo')).toBe('Go to {f}');
    expect(i18n.parts('assistant.unreadAcross', { accounts: '2 accounts' })).toEqual([
      { text: 'You have ' },
      { slot: 'unread' },
      { text: ' across 2 accounts.' },
    ]);
    i18n.setPreference('es');
    expect(i18n.parts('assistant.unreadAcross', { accounts: '2 cuentas' })).toEqual([
      { text: 'Tiene ' },
      { slot: 'unread' },
      { text: ' en 2 cuentas.' },
    ]);
  });

  it('shows Rust error messages in English and maps known codes in Spanish', async () => {
    const i18n = create('en-GB');
    await settle();
    const refused = { code: 'tabMailAuthFailed', message: 'The mail server refused the user name or password.' };
    const unknown = { code: 'tabSomethingNew', message: 'A new kind of failure.' };
    expect(i18n.error(refused)).toBe(refused.message);
    expect(i18n.error(new Error('boom'))).toBe('boom');
    expect(i18n.error(undefined)).toBe('Something went wrong');
    i18n.setPreference('es');
    expect(i18n.error(refused)).toMatch(/^El servidor de correo ha rechazado/);
    expect(i18n.error(unknown)).toBe(unknown.message);
    expect(i18n.error(undefined)).toBe('Se ha producido un error');
  });

  it('has a Spanish entry with the same placeholders for every English one', () => {
    const placeholders = (text: string) => [...text.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
    const forms = (entry: unknown): string[] =>
      typeof entry === 'string' ? [entry] : Object.values(entry as Record<string, string>);
    for (const key of Object.keys(en) as (keyof typeof en)[]) {
      const english = placeholders(forms(en[key]).join(' '));
      const spanish = placeholders(forms(es[key]).join(' '));
      expect(new Set(spanish), key).toEqual(new Set(english));
    }
  });
});

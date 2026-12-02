import { TestBed } from '@angular/core/testing';

import { DesktopBridge } from '../desktop-bridge';
import { I18n, LANGUAGE_STORAGE_KEY, OS_LOCALE } from '../i18n';
import { testProviders } from '../testing';
import { Settings } from './settings';

const settle = () => new Promise((resolve) => setTimeout(resolve));

describe('Settings › Privacy & statistics', () => {
  async function render(privacyUrl: string | null) {
    const opened: number[] = [];
    TestBed.configureTestingModule({
      imports: [Settings],
      providers: [
        ...testProviders(),
        {
          provide: DesktopBridge,
          useValue: {
            available: true,
            statsInfo: async () => ({ available: true, enabled: true, asked: false, fields: ['A random install id'] }),
            setStatsEnabled: async () => null,
            privacyPolicyUrl: async () => privacyUrl,
            openPrivacyPolicy: async () => {
              opened.push(1);
            },
          },
        },
      ],
    });
    const fixture = TestBed.createComponent(Settings);
    fixture.detectChanges();
    await settle();
    await fixture.whenStable();
    const section = (fixture.nativeElement as HTMLElement).querySelector('[aria-labelledby="s-privacy"]')!;
    return { section, opened };
  }

  it('opens the compiled-in privacy policy through the desktop side', async () => {
    const { section, opened } = await render('https://tabellarius.example.com/privacy');
    const button = [...section.querySelectorAll('button')].find((b) => b.textContent?.includes('Privacy policy'));
    expect(button).toBeDefined();
    button!.click();
    await settle();
    expect(opened).toEqual([1]);
  });

  it('points to the website when the build has no policy link', async () => {
    const { section } = await render(null);
    expect([...section.querySelectorAll('button')].some((b) => b.textContent?.includes('Privacy policy'))).toBe(false);
    expect(section.textContent).toContain('/privacy on the Tabellarius website');
  });
});

describe('Settings › Language', () => {
  beforeEach(() => localStorage.removeItem(LANGUAGE_STORAGE_KEY));
  afterEach(() => {
    localStorage.removeItem(LANGUAGE_STORAGE_KEY);
    document.documentElement.lang = 'en';
  });

  it('follows the system by default and switches the whole page to Spanish at runtime', async () => {
    TestBed.configureTestingModule({
      imports: [Settings],
      providers: [
        ...testProviders(),
        { provide: OS_LOCALE, useValue: async () => 'en-US' },
        { provide: DesktopBridge, useValue: { available: false, statsInfo: async () => null, privacyPolicyUrl: async () => null } },
      ],
    });
    const fixture = TestBed.createComponent(Settings);
    fixture.detectChanges();
    await settle();
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    const section = () => root.querySelector('[aria-labelledby="s-lang"]')!;
    const radio = (value: string) => section().querySelector<HTMLInputElement>(`input[value="${value}"]`)!;

    expect(radio('system').checked).toBe(true);
    expect(section().textContent).toContain('Currently English, from your system language.');
    // Each option is named in its own language, with a date sample in its locale.
    expect(section().querySelector('[lang=es]')?.textContent).toContain('Fechas como jue, 5 mar');

    radio('es').click();
    await fixture.whenStable();
    expect(root.querySelector('h1')?.textContent).toBe('Configuración');
    expect(section().querySelector('h2')?.textContent).toBe('Idioma');
    expect(root.getAttribute('aria-label')).toBe('Configuración');
    expect(document.documentElement.lang).toBe('es');
    expect(TestBed.inject(I18n).preference()).toBe('es');
    expect(JSON.parse(localStorage.getItem(LANGUAGE_STORAGE_KEY)!).preference).toBe('es');
  });
});

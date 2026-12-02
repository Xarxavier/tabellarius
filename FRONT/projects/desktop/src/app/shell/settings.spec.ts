import { TestBed } from '@angular/core/testing';

import { DesktopBridge } from '../desktop-bridge';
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

import { TestBed } from '@angular/core/testing';

import { DesktopBridge, StatsInfo } from '../desktop-bridge';
import { StatsPrompt } from './stats-prompt';

const settle = () => new Promise((resolve) => setTimeout(resolve));

describe('StatsPrompt (opt-in policy A, not mounted under B)', () => {
  function render(info: StatsInfo | null) {
    const calls: boolean[] = [];
    TestBed.configureTestingModule({
      imports: [StatsPrompt],
      providers: [
        {
          provide: DesktopBridge,
          useValue: {
            statsInfo: async () => info,
            setStatsEnabled: async (enabled: boolean) => {
              calls.push(enabled);
              return info && { ...info, enabled, asked: true };
            },
          },
        },
      ],
    });
    return { fixture: TestBed.createComponent(StatsPrompt), calls };
  }

  const fields = ['A random install id'];

  it('asks once, with no preselected answer, and records the choice', async () => {
    const { fixture, calls } = render({ available: true, enabled: false, asked: false, fields });
    fixture.detectChanges();
    await settle();
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    const buttons = [...root.querySelectorAll('button')];
    expect(buttons.map((b) => b.textContent?.trim())).toEqual(['Allow', "Don't allow"]);
    expect(buttons.some((b) => b.classList.contains('btn-primary'))).toBe(false);
    expect(root.textContent).toContain('A random install id');
    buttons[1]!.click();
    await settle();
    await fixture.whenStable();
    expect(calls).toEqual([false]);
    expect(root.querySelector('[role=dialog]')).toBeNull();
  });

  it('stays hidden when already answered or when the build has no endpoint', async () => {
    for (const info of [
      { available: true, enabled: true, asked: true, fields },
      { available: false, enabled: false, asked: false, fields },
      null,
    ]) {
      TestBed.resetTestingModule();
      const { fixture } = render(info);
      fixture.detectChanges();
      await settle();
      await fixture.whenStable();
      expect((fixture.nativeElement as HTMLElement).querySelector('[role=dialog]')).toBeNull();
    }
  });
});

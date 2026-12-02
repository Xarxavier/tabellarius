import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { App } from '../app';
import { DesktopBridge } from '../desktop-bridge';
import { testProviders } from '../testing';
import { FakeWindowState } from '../testing/fake-window-state';
import { TauriWindowState, WindowState } from './window-state';

describe('WindowState', () => {
  it('outside Tauri the window is never maximized', () => {
    TestBed.configureTestingModule({});
    const state = TestBed.inject(WindowState);
    expect(state).toBeInstanceOf(TauriWindowState);
    expect(state.maximized()).toBe(false);
  });
});

describe('maximize / restore caption button', () => {
  let windowState: FakeWindowState;

  beforeEach(() => {
    TestBed.configureTestingModule({
      imports: [App],
      providers: [
        ...testProviders(),
        { provide: DesktopBridge, useValue: { available: false } },
        { provide: WindowState, useClass: FakeWindowState },
      ],
    });
    windowState = TestBed.inject(WindowState) as FakeWindowState;
  });

  afterEach(() => TestBed.inject(ToastService).clear());

  async function render() {
    const fixture = TestBed.createComponent(App);
    await fixture.whenStable();
    const host = fixture.nativeElement as HTMLElement;
    const button = () => host.querySelector<HTMLButtonElement>('.capbtns [tabSnapMaximize]')!;
    return { fixture, host, button };
  }

  it('shows Maximize with the single-square glyph and rounded corners when not maximized', async () => {
    const { host, button } = await render();
    expect(button().getAttribute('aria-label')).toBe('Maximize');
    expect(button().getAttribute('title')).toBe('Maximize');
    expect(button().dataset['caption']).toBe('maximize');
    expect(button().querySelectorAll('svg rect')).toHaveLength(1);
    expect(button().querySelector('svg path')).toBeNull();
    expect(host.hasAttribute('data-maximized')).toBe(false);
  });

  it('switches to Restore with the overlapping-squares glyph and square corners when maximized', async () => {
    const { fixture, host, button } = await render();
    windowState.maximized.set(true);
    await fixture.whenStable();
    expect(button().getAttribute('aria-label')).toBe('Restore');
    expect(button().getAttribute('title')).toBe('Restore');
    expect(button().dataset['caption']).toBe('restore');
    expect(button().querySelector('svg rect')).not.toBeNull();
    expect(button().querySelector('svg path')).not.toBeNull();
    expect(host.hasAttribute('data-maximized')).toBe(true);

    windowState.maximized.set(false);
    await fixture.whenStable();
    expect(button().getAttribute('aria-label')).toBe('Maximize');
    expect(host.hasAttribute('data-maximized')).toBe(false);
  });
});

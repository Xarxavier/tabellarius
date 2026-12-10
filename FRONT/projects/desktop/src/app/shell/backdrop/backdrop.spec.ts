import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { testProviders } from '../../testing';
import { FakeWindowState } from '../../testing/fake-window-state';
import { Appearance } from '../appearance';
import { WindowState } from '../window-state';
import { Backdrop, effectiveVariant, NO_GL_NOTICE_KEY } from './backdrop';

const NOTICE = 'Graphics acceleration is not available, so the background uses the Minimal style.';

/** A Canvas 2D context that accepts every call and draws nothing. */
function fake2d(canvas: HTMLCanvasElement): CanvasRenderingContext2D {
  const noop: () => unknown = () => new Proxy({}, { get: () => noop });
  return new Proxy({ canvas } as Record<string | symbol, unknown>, {
    get: (target, key) => (key in target ? target[key] : noop),
  }) as unknown as CanvasRenderingContext2D;
}

describe('effectiveVariant', () => {
  it('turns the WebGL variants into Minimal without WebGL and keeps the others', () => {
    expect(effectiveVariant('constellation', false)).toBe('minimal');
    expect(effectiveVariant('horizon', false)).toBe('minimal');
    expect(effectiveVariant('none', false)).toBe('none');
    expect(effectiveVariant('horizon', true)).toBe('horizon');
  });
});

describe('Backdrop without WebGL', () => {
  const original = HTMLCanvasElement.prototype.getContext;

  beforeEach(() => {
    // Canvas 2D works, WebGL does not (no GPU, or only software rendering).
    HTMLCanvasElement.prototype.getContext = function (this: HTMLCanvasElement, type: string) {
      return type === '2d' ? fake2d(this) : null;
    } as typeof HTMLCanvasElement.prototype.getContext;
  });

  afterEach(() => {
    HTMLCanvasElement.prototype.getContext = original;
  });

  async function render() {
    TestBed.configureTestingModule({
      imports: [Backdrop],
      providers: [...testProviders(), { provide: WindowState, useClass: FakeWindowState }],
    });
    const fixture = TestBed.createComponent(Backdrop);
    await fixture.whenStable();
    return fixture;
  }

  const notices = () =>
    TestBed.inject(ToastService)
      .toasts()
      .filter((t) => t.message === NOTICE);

  it('falls back to Minimal with a one-time notice, remembered for later sessions', async () => {
    const fixture = await render();
    const el = fixture.nativeElement as HTMLElement;
    expect(TestBed.inject(Appearance).background()).toBe('constellation');
    expect(notices()).toHaveLength(1);
    expect(localStorage.getItem(NO_GL_NOTICE_KEY)).toBe('1');
    // The setting is kept (a GPU may be there next time); no WebGL canvas is left behind.
    expect(el.querySelector('canvas.gl')).toBeNull();

    // Choosing another WebGL variant in the same session never shows the notice again.
    TestBed.inject(Appearance).background.set('horizon');
    await fixture.whenStable();
    expect(notices()).toHaveLength(1);
    expect(el.querySelector('canvas.gl')).toBeNull();
    fixture.destroy();
  });

  it('does not show the notice again once it was shown', async () => {
    localStorage.setItem(NO_GL_NOTICE_KEY, '1');
    const fixture = await render();
    expect(notices()).toHaveLength(0);
    fixture.destroy();
  });
});

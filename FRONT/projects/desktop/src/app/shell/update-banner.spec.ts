import { TestBed } from '@angular/core/testing';

import { I18n } from '../i18n';
import { TauriBridge } from '../tauri-bridge';
import { FakeTauriBridge } from '../testing/fake-tauri-bridge';
import { UpdateBanner } from './update-banner';
import {
  UPDATE_FOCUS_EVENT,
  UPDATE_STATUS_EVENT,
  UpdateService,
  UpdateStatus,
} from './update.service';

/** Lets the fake bridge's promise chains finish (microtasks only: no timers, no frames). */
async function flush(): Promise<void> {
  for (let i = 0; i < 10; i++) await Promise.resolve();
}

function status(partial: Partial<UpdateStatus> = {}): UpdateStatus {
  return {
    enabled: true,
    current: '0.3.0',
    available: '0.4.0',
    dismissed: false,
    canInstall: true,
    checkFailing: false,
    phase: { state: 'idle' },
    ...partial,
  };
}

describe('UpdateBanner', () => {
  let bridge: FakeTauriBridge;

  async function render(initial: UpdateStatus | null) {
    bridge = new FakeTauriBridge();
    bridge.handlers['update_status'] = () => initial;
    bridge.handlers['update_dismiss'] = ({ version }) =>
      status({ ...initial, available: version as string, dismissed: true });
    TestBed.configureTestingModule({
      imports: [UpdateBanner],
      providers: [{ provide: TauriBridge, useValue: bridge }],
    });
    const fixture = TestBed.createComponent(UpdateBanner);
    await flush();
    await fixture.whenStable();
    return fixture;
  }

  const root = (fixture: { nativeElement: unknown }) => fixture.nativeElement as HTMLElement;
  const buttons = (fixture: { nativeElement: unknown }) =>
    [...root(fixture).querySelectorAll('button')].map((b) => b.textContent?.trim());

  it('shows the new version with Update now and Later', async () => {
    const fixture = await render(status());
    expect(root(fixture).querySelector('h2')?.textContent).toBe('Tabellarius 0.4.0 is available');
    expect(root(fixture).textContent).toContain('You have version 0.3.0');
    expect(buttons(fixture)).toEqual(['Update now', 'Later']);
  });

  it('stays hidden without a newer version, after Later, in builds that never check and outside the app', async () => {
    for (const initial of [
      status({ available: null }),
      status({ dismissed: true }),
      status({ enabled: false }),
      null,
    ]) {
      TestBed.resetTestingModule();
      const fixture = await render(initial);
      expect(root(fixture).querySelector('section'), JSON.stringify(initial)).toBeNull();
    }
  });

  it('Later hides it for this version and a newer version shows it again', async () => {
    const fixture = await render(status());
    root(fixture).querySelectorAll('button')[1]!.click();
    await flush();
    await fixture.whenStable();
    expect(bridge.callsOf('update_dismiss')).toEqual([{ version: '0.4.0' }]);
    expect(root(fixture).querySelector('section')).toBeNull();

    // The next check finds 0.5.0: the backend reports it as not dismissed (dismissal is per
    // version), while 0.4.0 stays remembered as dismissed.
    bridge.emit(UPDATE_STATUS_EVENT, status({ available: '0.5.0', dismissed: false }));
    await fixture.whenStable();
    expect(root(fixture).querySelector('h2')?.textContent).toBe('Tabellarius 0.5.0 is available');
  });

  it('Update now shows progress, then installing, without actions while busy', async () => {
    const fixture = await render(status());
    root(fixture).querySelector('button')!.click();
    await flush();
    expect(bridge.callsOf('update_install')).toEqual([{}]);

    bridge.emit(
      UPDATE_STATUS_EVENT,
      status({ phase: { state: 'downloading', received: 25, total: 100 } }),
    );
    await fixture.whenStable();
    expect(root(fixture).textContent).toContain('Downloading… 25 %');
    expect(root(fixture).querySelector('[role=progressbar]')?.getAttribute('aria-valuenow')).toBe(
      '25',
    );
    expect(buttons(fixture)).toEqual([]);

    bridge.emit(UPDATE_STATUS_EVENT, status({ phase: { state: 'installing' } }));
    await fixture.whenStable();
    expect(root(fixture).textContent).toContain('Verifying and installing…');
    expect(root(fixture).querySelector('[role=progressbar]')).toBeNull();
  });

  it('explains a refused download and offers to try again', async () => {
    const fixture = await render(status());
    bridge.emit(
      UPDATE_STATUS_EVENT,
      status({ phase: { state: 'failed', code: 'tabUpdateHashMismatch', message: 'x' } }),
    );
    await fixture.whenStable();
    expect(root(fixture).textContent).toContain('did not match the published checksum');
    expect(buttons(fixture)).toEqual(['Try again', 'Later']);
  });

  it('a copy not installed with the installer only gets the hint', async () => {
    const fixture = await render(status({ canInstall: false }));
    expect(root(fixture).textContent).toContain('run the installer command again');
    expect(buttons(fixture)).toEqual(['Later']);
  });

  it('a clicked notification brings a dismissed banner back and focuses Update now', async () => {
    const fixture = await render(status({ dismissed: true }));
    expect(root(fixture).querySelector('section')).toBeNull();
    bridge.emit(UPDATE_FOCUS_EVENT);
    await fixture.whenStable();
    expect(TestBed.inject(UpdateService).focusRequests()).toBe(1);
    expect(document.activeElement?.textContent?.trim()).toBe('Update now');
  });

  it('a clicked notification does not bring back a different version later dismissed', async () => {
    const fixture = await render(status({ dismissed: true }));
    bridge.emit(UPDATE_FOCUS_EVENT);
    await fixture.whenStable();
    expect(root(fixture).querySelector('section')).not.toBeNull();
    bridge.emit(UPDATE_STATUS_EVENT, status({ available: '0.5.0', dismissed: true }));
    await fixture.whenStable();
    expect(root(fixture).querySelector('section')).toBeNull();
  });

  it('a handoff that did not start keeps the current version and offers to try again', async () => {
    const fixture = await render(status());
    bridge.emit(
      UPDATE_STATUS_EVENT,
      status({ phase: { state: 'failed', code: 'tabUpdateRestartFailed', message: 'x' } }),
    );
    await fixture.whenStable();
    expect(root(fixture).textContent).toContain('did not start, so your current version was kept');
    expect(buttons(fixture)).toEqual(['Try again', 'Later']);
  });

  it('an update that could not be undone asks to run the installer, even without a newer version', async () => {
    const fixture = await render(
      status({
        available: null,
        phase: { state: 'failed', code: 'tabUpdateRollbackFailed', message: 'x' },
      }),
    );
    expect(root(fixture).querySelector('h2')?.textContent).toBe('Tabellarius needs to be repaired');
    expect(root(fixture).textContent).toContain('Run the installer command again');
    expect(buttons(fixture)).toEqual([]);
  });

  it('says quietly when updates could not be checked for a while, until Later', async () => {
    const fixture = await render(status({ available: null, checkFailing: true }));
    expect(root(fixture).querySelector('h2')?.textContent).toBe('Can’t check for updates');
    expect(root(fixture).querySelector('section')?.classList).toContain('is-quiet');
    expect(buttons(fixture)).toEqual(['Later']);
    root(fixture).querySelector('button')!.click();
    await flush();
    await fixture.whenStable();
    expect(root(fixture).querySelector('section')).toBeNull();
    expect(bridge.callsOf('update_dismiss')).toEqual([]);
  });

  it('says at once when the published update was refused for its signature, until Later', async () => {
    for (const code of ['tabUpdateSignatureMissing', 'tabUpdateSignatureInvalid']) {
      TestBed.resetTestingModule();
      const fixture = await render(
        status({ available: null, phase: { state: 'failed', code, message: 'refused' } }),
      );
      expect(root(fixture).querySelector('h2')?.textContent).toBe('Update refused');
      expect(root(fixture).textContent).toContain('not signed by the Tabellarius developers');
      expect(buttons(fixture)).toEqual(['Later']);
      root(fixture).querySelector('button')!.click();
      await flush();
      await fixture.whenStable();
      expect(root(fixture).querySelector('section')).toBeNull();
      expect(bridge.callsOf('update_dismiss')).toEqual([]);
    }
  });

  it('speaks Spanish', async () => {
    const fixture = await render(status());
    TestBed.inject(I18n).setPreference('es');
    await fixture.whenStable();
    expect(root(fixture).querySelector('h2')?.textContent).toBe(
      'Tabellarius 0.4.0 está disponible',
    );
    expect(buttons(fixture)).toEqual(['Actualizar ahora', 'Más tarde']);
    bridge.emit(UPDATE_STATUS_EVENT, status({ available: null, checkFailing: true }));
    await fixture.whenStable();
    expect(root(fixture).querySelector('h2')?.textContent).toBe(
      'No se pueden buscar actualizaciones',
    );
  });
});

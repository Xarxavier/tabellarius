import { TestBed } from '@angular/core/testing';

import {
  Appearance,
  APPEARANCE_DEFAULTS,
  APPEARANCE_STORAGE_KEY,
  INTENSITY_RANGE,
  LEGACY_FOLDER_PANE_KEY,
  normalizeAppearance,
  PANEL_OPACITY_RANGE,
} from './appearance';

describe('normalizeAppearance', () => {
  it('gives the defaults for nothing stored or garbage', () => {
    expect(normalizeAppearance(null)).toEqual(APPEARANCE_DEFAULTS);
    expect(normalizeAppearance('nope')).toEqual(APPEARANCE_DEFAULTS);
    expect(normalizeAppearance([1, 2])).toEqual(APPEARANCE_DEFAULTS);
  });

  it('defaults to the Constellation background with readable panels and the pointer ring', () => {
    expect(APPEARANCE_DEFAULTS.background).toBe('constellation');
    expect(APPEARANCE_DEFAULTS.panelOpacity).toBeGreaterThanOrEqual(0.8);
    expect(APPEARANCE_DEFAULTS.pointerRing).toBe(true);
    expect(APPEARANCE_DEFAULTS.compactSidebar).toBe(false);
  });

  it('keeps the choices stored before the background existed', () => {
    const old = { accent: 'mint', glow: 0.3, starDrift: false, density: 'compact' } as const;
    expect(normalizeAppearance(old)).toEqual({
      ...APPEARANCE_DEFAULTS,
      accent: 'mint',
      glow: 0.3,
      motion: false,
      density: 'compact',
    });
  });

  it('migrates a hidden folder pane to the compact sidebar', () => {
    expect(normalizeAppearance(null, '0').compactSidebar).toBe(true);
    expect(normalizeAppearance(null, '1').compactSidebar).toBe(false);
    // An explicit choice wins over the old flag.
    expect(normalizeAppearance({ compactSidebar: false }, '0').compactSidebar).toBe(false);
  });

  it('clamps numbers and drops unknown values', () => {
    const s = normalizeAppearance({
      accent: 'neon',
      glow: 7,
      background: 'plasma',
      intensity: 0,
      panelOpacity: 0.1,
      pointerRing: 'yes',
      density: 'tiny',
    });
    expect(s.accent).toBe('teal');
    expect(s.glow).toBe(1);
    expect(s.background).toBe('constellation');
    expect(s.intensity).toBe(0.2);
    // Never below 0.6: text stays readable over a bright background.
    expect(s.panelOpacity).toBe(0.6);
    expect(s.pointerRing).toBe(true);
    expect(s.density).toBe('comfortable');
    expect(normalizeAppearance({ intensity: Number.NaN }).intensity).toBe(
      APPEARANCE_DEFAULTS.intensity,
    );
  });
});

describe('Appearance', () => {
  it('applies the panel opacity and remembers every setting, dropping the old folder flag', () => {
    localStorage.setItem(LEGACY_FOLDER_PANE_KEY, '0');
    TestBed.configureTestingModule({});
    const appearance = TestBed.inject(Appearance);
    expect(appearance.compactSidebar()).toBe(true);
    appearance.background.set('horizon');
    appearance.panelOpacity.set(0.9);
    TestBed.tick();
    expect(document.documentElement.style.getPropertyValue('--panel-alpha')).toBe('0.9');
    const stored = JSON.parse(localStorage.getItem(APPEARANCE_STORAGE_KEY)!);
    expect(stored).toMatchObject({
      background: 'horizon',
      panelOpacity: 0.9,
      compactSidebar: true,
    });
    expect(localStorage.getItem(LEGACY_FOLDER_PANE_KEY)).toBeNull();

    TestBed.resetTestingModule();
    TestBed.configureTestingModule({});
    expect(TestBed.inject(Appearance).background()).toBe('horizon');
  });

  it('stores the motion setting under its original key so older choices carry over', () => {
    localStorage.setItem(APPEARANCE_STORAGE_KEY, JSON.stringify({ starDrift: false }));
    TestBed.configureTestingModule({});
    const appearance = TestBed.inject(Appearance);
    expect(appearance.motion()).toBe(false);
    appearance.motion.set(true);
    TestBed.tick();
    const stored = JSON.parse(localStorage.getItem(APPEARANCE_STORAGE_KEY)!);
    expect(stored.starDrift).toBe(true);
    expect('motion' in stored).toBe(false);
  });

  it('clamps every write to the ranges, not only what is loaded', () => {
    TestBed.configureTestingModule({});
    const appearance = TestBed.inject(Appearance);
    appearance.panelOpacity.set(0.1);
    expect(appearance.panelOpacity()).toBe(PANEL_OPACITY_RANGE.min);
    appearance.panelOpacity.update((v) => v + 5);
    expect(appearance.panelOpacity()).toBe(PANEL_OPACITY_RANGE.max);
    appearance.intensity.set(-3);
    expect(appearance.intensity()).toBe(INTENSITY_RANGE.min);
    appearance.glow.set(4);
    expect(appearance.glow()).toBe(1);
    // Not a number: the current value stays.
    appearance.intensity.set(0.5);
    appearance.intensity.set(Number.NaN);
    expect(appearance.intensity()).toBe(0.5);
    TestBed.tick();
    expect(document.documentElement.style.getPropertyValue('--panel-alpha')).toBe(
      String(PANEL_OPACITY_RANGE.max),
    );
  });
});

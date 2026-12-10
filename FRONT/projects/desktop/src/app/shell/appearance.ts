import { DOCUMENT } from '@angular/common';
import { DestroyRef, effect, inject, Injectable, signal, WritableSignal } from '@angular/core';

export type Accent = 'teal' | 'ice' | 'mint' | 'rose';
export type Density = 'comfortable' | 'compact';
/** The animated background behind the window (see `shell/backdrop`). */
export type BackgroundVariant = 'constellation' | 'horizon' | 'minimal' | 'none';

export const ACCENTS: readonly { id: Accent; label: string; colors: [string, string] }[] = [
  { id: 'teal', label: 'Teal · Violet', colors: ['#4fe3d0', '#a78bfa'] },
  { id: 'ice', label: 'Ice · Indigo', colors: ['#67d4ff', '#9198ff'] },
  { id: 'mint', label: 'Mint · Sky', colors: ['#7ef0b0', '#6cb8ff'] },
  { id: 'rose', label: 'Rose · Violet', colors: ['#ff9fcf', '#b18cff'] },
];

export const BACKGROUND_VARIANTS: readonly BackgroundVariant[] = [
  'constellation',
  'horizon',
  'minimal',
  'none',
];

/** Allowed range of the glow slider. */
export const GLOW_RANGE = { min: 0, max: 1 } as const;
/** Allowed ranges of the two background sliders. */
export const INTENSITY_RANGE = { min: 0.2, max: 1 } as const;
/**
 * Panel opacity never goes below 0.6: panels hold body text over an animated background, and
 * lower values let bright parts of it (the Horizon disk) drop text contrast under WCAG AA.
 */
export const PANEL_OPACITY_RANGE = { min: 0.6, max: 0.95 } as const;

export interface AppearanceSettings {
  readonly accent: Accent;
  readonly glow: number;
  /** Animate the background after input (stored as `starDrift`, see `STORED_MOTION_KEY`). */
  readonly motion: boolean;
  readonly density: Density;
  readonly background: BackgroundVariant;
  readonly intensity: number;
  readonly panelOpacity: number;
  /** Highlight ring around the mouse pointer. */
  readonly pointerRing: boolean;
  /** Sidebar showing only monograms and icons. */
  readonly compactSidebar: boolean;
}

export const APPEARANCE_DEFAULTS: AppearanceSettings = {
  accent: 'teal',
  glow: 0.7,
  motion: true,
  density: 'comfortable',
  background: 'constellation',
  intensity: 0.8,
  panelOpacity: 0.8,
  pointerRing: true,
  compactSidebar: false,
};

export const APPEARANCE_STORAGE_KEY = 'tabellarius.appearance';
/** `motion` is stored under its original name so choices made by older versions carry over. */
export const STORED_MOTION_KEY = 'starDrift';
/** Before the compact sidebar existed the folder pane could be hidden ('0'); now it turns compact. */
export const LEGACY_FOLDER_PANE_KEY = 'tabellarius.folderPane';

const ACCENT_IDS = new Set<string>(ACCENTS.map((a) => a.id));

function pick<T>(value: unknown, valid: (v: unknown) => v is T, fallback: T): T {
  return valid(value) ? value : fallback;
}

function number(value: unknown, min: number, max: number, fallback: number): number {
  return typeof value === 'number' && Number.isFinite(value)
    ? Math.min(max, Math.max(min, value))
    : fallback;
}

/**
 * A number signal that clamps every write to `range` (a non-finite value keeps the current one),
 * so no caller (settings slider, palette, test) can set a value the stored path would reject.
 */
export function rangedSignal(
  initial: number,
  range: { readonly min: number; readonly max: number },
): WritableSignal<number> {
  const s = signal(number(initial, range.min, range.max, range.min));
  const set = s.set.bind(s);
  s.set = (value: number) => set(number(value, range.min, range.max, s()));
  s.update = (fn: (value: number) => number) => s.set(fn(s()));
  return s;
}

const isBool = (v: unknown): v is boolean => typeof v === 'boolean';

/**
 * Stored appearance → valid settings. Unknown or malformed values fall back to the defaults,
 * numbers are clamped to their ranges, and settings stored by older versions are migrated: a
 * hidden folder pane (`legacyFolderPane === '0'`) becomes the compact sidebar.
 */
export function normalizeAppearance(
  raw: unknown,
  legacyFolderPane: string | null = null,
): AppearanceSettings {
  const s = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
  const d = APPEARANCE_DEFAULTS;
  return {
    accent: pick(
      s['accent'],
      (v): v is Accent => typeof v === 'string' && ACCENT_IDS.has(v),
      d.accent,
    ),
    glow: number(s['glow'], GLOW_RANGE.min, GLOW_RANGE.max, d.glow),
    motion: pick(s[STORED_MOTION_KEY], isBool, d.motion),
    density: pick(
      s['density'],
      (v): v is Density => v === 'comfortable' || v === 'compact',
      d.density,
    ),
    background: pick(
      s['background'],
      (v): v is BackgroundVariant =>
        typeof v === 'string' && (BACKGROUND_VARIANTS as readonly string[]).includes(v),
      d.background,
    ),
    intensity: number(s['intensity'], INTENSITY_RANGE.min, INTENSITY_RANGE.max, d.intensity),
    panelOpacity: number(
      s['panelOpacity'],
      PANEL_OPACITY_RANGE.min,
      PANEL_OPACITY_RANGE.max,
      d.panelOpacity,
    ),
    pointerRing: pick(s['pointerRing'], isBool, d.pointerRing),
    compactSidebar: pick(s['compactSidebar'], isBool, legacyFolderPane === '0'),
  };
}

/** Settings → the stored JSON object (`motion` under its original key). */
export function storedAppearance(settings: AppearanceSettings): Record<string, unknown> {
  const { motion, ...rest } = settings;
  return { ...rest, [STORED_MOTION_KEY]: motion };
}

function load(): AppearanceSettings {
  try {
    const raw = localStorage.getItem(APPEARANCE_STORAGE_KEY);
    return normalizeAppearance(
      raw ? (JSON.parse(raw) as unknown) : null,
      localStorage.getItem(LEGACY_FOLDER_PANE_KEY),
    );
  } catch {
    return APPEARANCE_DEFAULTS;
  }
}

/**
 * Visual preferences, applied to the document root (data attributes + CSS variables) and kept
 * in local storage. Also pauses every CSS animation while the window is hidden.
 */
@Injectable({ providedIn: 'root' })
export class Appearance {
  private readonly initial = load();
  readonly accent = signal<Accent>(this.initial.accent);
  readonly glow = rangedSignal(this.initial.glow, GLOW_RANGE);
  readonly motion = signal(this.initial.motion);
  readonly density = signal<Density>(this.initial.density);
  readonly background = signal<BackgroundVariant>(this.initial.background);
  readonly intensity = rangedSignal(this.initial.intensity, INTENSITY_RANGE);
  readonly panelOpacity = rangedSignal(this.initial.panelOpacity, PANEL_OPACITY_RANGE);
  readonly pointerRing = signal(this.initial.pointerRing);
  readonly compactSidebar = signal(this.initial.compactSidebar);

  constructor() {
    const doc = inject(DOCUMENT);
    const root = doc.documentElement;
    effect(() => {
      const settings: AppearanceSettings = {
        accent: this.accent(),
        glow: this.glow(),
        motion: this.motion(),
        density: this.density(),
        background: this.background(),
        intensity: this.intensity(),
        panelOpacity: this.panelOpacity(),
        pointerRing: this.pointerRing(),
        compactSidebar: this.compactSidebar(),
      };
      if (settings.accent === 'teal') root.removeAttribute('data-accent');
      else root.setAttribute('data-accent', settings.accent);
      root.style.setProperty('--hud-glow', String(settings.glow));
      root.style.setProperty('--panel-alpha', String(settings.panelOpacity));
      root.setAttribute('data-density', settings.density);
      try {
        localStorage.setItem(APPEARANCE_STORAGE_KEY, JSON.stringify(storedAppearance(settings)));
        localStorage.removeItem(LEGACY_FOLDER_PANE_KEY);
      } catch {
        // Storage unavailable: preferences just don't persist.
      }
    });

    const onVisibility = () => root.toggleAttribute('data-window-hidden', doc.hidden);
    doc.addEventListener('visibilitychange', onVisibility);
    inject(DestroyRef).onDestroy(() => doc.removeEventListener('visibilitychange', onVisibility));
  }

  toggleDensity(): Density {
    const next: Density = this.density() === 'compact' ? 'comfortable' : 'compact';
    this.density.set(next);
    return next;
  }

  toggleCompactSidebar(): boolean {
    const next = !this.compactSidebar();
    this.compactSidebar.set(next);
    return next;
  }
}

import { DOCUMENT } from '@angular/common';
import { DestroyRef, effect, inject, Injectable, signal } from '@angular/core';

export type Accent = 'teal' | 'ice' | 'mint' | 'rose';
export type Density = 'comfortable' | 'compact';

export const ACCENTS: readonly { id: Accent; label: string; colors: [string, string] }[] = [
  { id: 'teal', label: 'Teal · Violet', colors: ['#4fe3d0', '#a78bfa'] },
  { id: 'ice', label: 'Ice · Indigo', colors: ['#67d4ff', '#9198ff'] },
  { id: 'mint', label: 'Mint · Sky', colors: ['#7ef0b0', '#6cb8ff'] },
  { id: 'rose', label: 'Rose · Violet', colors: ['#ff9fcf', '#b18cff'] },
];

interface Stored {
  accent: Accent;
  glow: number;
  starDrift: boolean;
  density: Density;
}

const STORAGE_KEY = 'tabellarius.appearance';
const DEFAULTS: Stored = { accent: 'teal', glow: 0.7, starDrift: true, density: 'comfortable' };

function load(): Stored {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    return raw ? { ...DEFAULTS, ...(JSON.parse(raw) as Partial<Stored>) } : DEFAULTS;
  } catch {
    return DEFAULTS;
  }
}

/**
 * Visual preferences, applied to the document root (data attributes + CSS variables) and kept
 * in local storage. Also pauses every animation while the window is hidden.
 */
@Injectable({ providedIn: 'root' })
export class Appearance {
  private readonly initial = load();
  readonly accent = signal<Accent>(this.initial.accent);
  readonly glow = signal(this.initial.glow);
  readonly starDrift = signal(this.initial.starDrift);
  readonly density = signal<Density>(this.initial.density);

  constructor() {
    const doc = inject(DOCUMENT);
    const root = doc.documentElement;
    effect(() => {
      const accent = this.accent();
      if (accent === 'teal') root.removeAttribute('data-accent');
      else root.setAttribute('data-accent', accent);
      root.style.setProperty('--hud-glow', String(this.glow()));
      root.toggleAttribute('data-still', !this.starDrift());
      root.setAttribute('data-density', this.density());
      try {
        localStorage.setItem(
          STORAGE_KEY,
          JSON.stringify({
            accent,
            glow: this.glow(),
            starDrift: this.starDrift(),
            density: this.density(),
          } satisfies Stored),
        );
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
}

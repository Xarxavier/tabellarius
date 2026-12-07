import { DOCUMENT } from '@angular/common';
import { computed, effect, inject, Injectable, InjectionToken, signal } from '@angular/core';

import { inTauri } from '../desktop-bridge';
import type { Entry, Plural } from './catalog/types';
import { en, MessageKey } from './en';
import { es } from './es';
import { Language, LanguagePreference, languageFromLocale, LANGUAGES, LOCALES } from './language';

/** Values for `{name}` placeholders. Numbers are formatted for the active locale; `n` also picks the plural form. */
export type MessageParams = Readonly<Record<string, string | number>>;

/** A message split around the placeholders left unfilled, for templates that render rich parts (code, links). */
export type MessagePart = { readonly text: string; readonly slot?: undefined } | { readonly slot: string; readonly text?: undefined };

/** The OS display language as a BCP 47 tag (Rust `app_locale`), or `null` when unknown. Replaced in tests. */
export const OS_LOCALE = new InjectionToken<() => Promise<string | null>>('OS_LOCALE', {
  providedIn: 'root',
  factory: () => async () => {
    if (!inTauri()) return null;
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      return await invoke<string | null>('app_locale');
    } catch {
      return null;
    }
  },
});

const CATALOGS: Readonly<Record<Language, Readonly<Record<MessageKey, Entry>>>> = { en, es };

/** Stored next to the appearance settings, with the same local-storage mechanism. */
export const LANGUAGE_STORAGE_KEY = 'tabellarius.language';

interface Stored {
  preference: LanguagePreference;
  /** Last OS language seen, so the next start renders in it before the OS answers. */
  system?: Language;
}

function load(): Stored {
  try {
    const raw = localStorage.getItem(LANGUAGE_STORAGE_KEY);
    const parsed = raw ? (JSON.parse(raw) as Partial<Stored>) : {};
    const preference = parsed.preference === 'en' || parsed.preference === 'es' ? parsed.preference : 'system';
    const system = parsed.system && LANGUAGES.includes(parsed.system) ? parsed.system : undefined;
    return { preference, system };
  } catch {
    return { preference: 'system' };
  }
}

function browserLanguage(): Language {
  if (typeof navigator === 'undefined') return 'en';
  return languageFromLocale(navigator.languages?.[0] ?? navigator.language);
}

const PLACEHOLDER = /\{(\w+)\}/g;

/**
 * Runtime UI translation (English / Spanish) without a rebuild: typed catalogs (`en.ts`, `es.ts`),
 * `t()` for text, plural forms through `Intl.PluralRules`, and the locale for dates and numbers.
 * The default follows the OS language (Rust `app_locale`, then `navigator.language`); anything
 * that is not Spanish is English. Reading `t()` inside a template or `computed` re-renders it
 * when the language changes. Mail content is never translated.
 */
@Injectable({ providedIn: 'root' })
export class I18n {
  private readonly stored = load();
  /** What the user chose in Settings. */
  readonly preference = signal<LanguagePreference>(this.stored.preference);
  /** The OS display language (best known so far). */
  readonly systemLanguage = signal<Language>(this.stored.system ?? browserLanguage());
  readonly language = computed<Language>(() => {
    const preference = this.preference();
    return preference === 'system' ? this.systemLanguage() : preference;
  });
  /** Intl locale of the active language ('en-GB' or 'es-ES'). */
  readonly locale = computed(() => LOCALES[this.language()]);

  private readonly pluralRules = computed(() => new Intl.PluralRules(this.locale()));
  private readonly numberFormat = computed(() => new Intl.NumberFormat(this.locale()));
  private readonly dateFormats = new Map<string, Intl.DateTimeFormat>();

  constructor() {
    const root = inject(DOCUMENT).documentElement;
    effect(() => {
      const language = this.language();
      root.lang = language;
      try {
        localStorage.setItem(
          LANGUAGE_STORAGE_KEY,
          JSON.stringify({ preference: this.preference(), system: this.systemLanguage() } satisfies Stored),
        );
      } catch {
        // Storage unavailable: the choice just doesn't persist.
      }
    });
    const osLocale = inject(OS_LOCALE);
    void osLocale().then(
      (tag) => {
        if (tag) this.systemLanguage.set(languageFromLocale(tag));
      },
      () => undefined,
    );
  }

  setPreference(preference: LanguagePreference): void {
    this.preference.set(preference);
  }

  /** The message for `key` in the active language, placeholders filled (`n` selects plural forms). */
  t(key: MessageKey, params?: MessageParams): string {
    const template = this.template(key, params);
    return params ? template.replace(PLACEHOLDER, (all, name: string) => this.value(params, name) ?? all) : template;
  }

  /**
   * The message split into text and the placeholders not given in `params`, so a template can
   * render those as elements (for example `<code>`) in the word order of each language.
   */
  parts(key: MessageKey, params?: MessageParams): MessagePart[] {
    const template = this.template(key, params);
    const parts: MessagePart[] = [];
    let last = 0;
    for (const match of template.matchAll(PLACEHOLDER)) {
      const value = params ? this.value(params, match[1]) : undefined;
      if (value !== undefined) continue;
      if (match.index > last) parts.push({ text: this.fill(template.slice(last, match.index), params) });
      parts.push({ slot: match[1] });
      last = match.index + match[0].length;
    }
    if (last < template.length) parts.push({ text: this.fill(template.slice(last), params) });
    return parts;
  }

  /** A number formatted for the active locale. */
  number(value: number): string {
    return this.numberFormat().format(value);
  }

  /** A cached `Intl.DateTimeFormat` for the active locale. */
  dateFormat(options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
    const locale = this.locale();
    const id = locale + JSON.stringify(options);
    let format = this.dateFormats.get(id);
    if (!format) {
      format = new Intl.DateTimeFormat(locale, options);
      this.dateFormats.set(id, format);
    }
    return format;
  }

  /**
   * Text for an error from the Rust side (`{ code, message }`) or anything else thrown. English
   * shows Rust's own message (worded for people, and the most specific); other languages map the
   * stable code to a localized message and fall back to Rust's message when the code is unknown.
   */
  error(error: unknown): string {
    const message = errorMessageOf(error);
    const code = errorCodeOf(error);
    if (this.language() === 'en' && message) return message;
    const key = code ? (`error.${code}` as MessageKey) : null;
    if (key && key in en) return this.t(key);
    return message ?? this.t('error.generic');
  }

  private template(key: MessageKey, params?: MessageParams): string {
    const entry: Entry = CATALOGS[this.language()][key] ?? en[key] ?? key;
    if (typeof entry === 'string') return entry;
    const count = params?.['n'];
    return this.pluralForm(entry, typeof count === 'number' ? count : Number(count ?? 0));
  }

  private pluralForm(entry: Plural, count: number): string {
    const rule = this.pluralRules().select(count);
    if (rule === 'one') return entry.one;
    if (rule === 'many' && entry.many) return entry.many;
    return entry.other;
  }

  private value(params: MessageParams, name: string): string | undefined {
    const value = params[name];
    if (value === undefined) return undefined;
    return typeof value === 'number' ? this.number(value) : value;
  }

  private fill(text: string, params?: MessageParams): string {
    return params ? text.replace(PLACEHOLDER, (all, name: string) => this.value(params, name) ?? all) : text;
  }
}

function errorMessageOf(error: unknown): string | null {
  if (error && typeof error === 'object' && 'message' in error && typeof error.message === 'string' && error.message) {
    return error.message;
  }
  return typeof error === 'string' && error ? error : null;
}

/** The stable `code` of an error from the desktop side (`{ code, message }`), if any. */
export function errorCodeOf(error: unknown): string | null {
  return error && typeof error === 'object' && 'code' in error && typeof error.code === 'string' ? error.code : null;
}

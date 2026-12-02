/** Languages the desktop UI is translated into. */
export type Language = 'en' | 'es';

/** What the user chose in Settings: follow the OS, or a fixed language. */
export type LanguagePreference = 'system' | Language;

export const LANGUAGES: readonly Language[] = ['en', 'es'];

/** Locale used for dates, times and numbers of each language (Intl). */
export const LOCALES: Readonly<Record<Language, string>> = { en: 'en-GB', es: 'es-ES' };

/** Name of each language in itself, for the switch ("English", "Español"). */
export const LANGUAGE_NAMES: Readonly<Record<Language, string>> = { en: 'English', es: 'Español' };

/** Maps a BCP 47 tag ("es-ES", "es_419", "en-US") to a UI language: Spanish for "es*", else English. */
export function languageFromLocale(tag: string | null | undefined): Language {
  return /^es(?:[-_]|$)/i.test((tag ?? '').trim()) ? 'es' : 'en';
}

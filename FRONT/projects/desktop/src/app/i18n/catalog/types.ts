/**
 * A message whose wording depends on a count (`{n}`), selected with `Intl.PluralRules`
 * ("one" / "other"; "many" is used when a language defines it, else "other").
 */
export interface Plural {
  readonly one: string;
  readonly other: string;
  readonly many?: string;
}

/** One catalog entry: plain text with `{name}` placeholders, or plural forms. */
export type Entry = string | Plural;

/** The English catalog of an area: the source of truth for keys and plural shape. */
export type Catalog = Readonly<Record<string, Entry>>;

/**
 * A translation of catalog `C`: every key present, plain entries stay plain and plural entries
 * stay plural (the compiler rejects a missing or extra key).
 */
export type Translation<C extends Catalog> = { readonly [K in keyof C]: C[K] extends string ? string : Plural };

/**
 * Email signatures: several named ones per account, and per account a default for new messages
 * and one for replies and forwards (each may be none). Stored by the desktop side in the
 * encrypted mail store; their HTML is sanitized there with the same allowlist as sent mail, and
 * inline images stay embedded (`data:` URLs) until a message that contains them is sent.
 */

/** A stored signature. */
export interface Signature {
  readonly id: string;
  readonly accountId: string;
  readonly name: string;
  /** Sanitized HTML (what the composer's editor produces). */
  readonly html: string;
}

/** An account's default signatures (`null`: no signature). */
export interface SignatureDefaults {
  readonly accountId: string;
  readonly newId: string | null;
  readonly replyId: string | null;
}

/** Every signature and every account's defaults (`mail_signatures`). */
export interface SignatureSet {
  readonly signatures: readonly Signature[];
  readonly defaults: readonly SignatureDefaults[];
}

/** What `saveSignature` takes (no `id`: a new signature). */
export interface SignatureInput {
  readonly id?: string;
  readonly accountId: string;
  readonly name: string;
  readonly html: string;
}

/** Which default applies: a new message, or a reply, reply-all or forward. */
export type SignatureUse = 'new' | 'reply';

export const EMPTY_SIGNATURES: SignatureSet = { signatures: [], defaults: [] };

/** An account's signatures, in the order they were created. */
export function signaturesOf(set: SignatureSet, accountId: string): Signature[] {
  return set.signatures.filter((s) => s.accountId === accountId);
}

/** The account's defaults (none set: no signature). */
export function defaultsOf(set: SignatureSet, accountId: string): SignatureDefaults {
  return (
    set.defaults.find((d) => d.accountId === accountId) ?? { accountId, newId: null, replyId: null }
  );
}

/** The signature a composer opened for this use starts with, or `null`. */
export function defaultSignature(
  set: SignatureSet,
  accountId: string,
  use: SignatureUse,
): Signature | null {
  const defaults = defaultsOf(set, accountId);
  const id = use === 'new' ? defaults.newId : defaults.replyId;
  return (id && set.signatures.find((s) => s.id === id && s.accountId === accountId)) || null;
}

/** The set after a signature was saved (added or replaced). */
export function withSaved(set: SignatureSet, saved: Signature): SignatureSet {
  const exists = set.signatures.some((s) => s.id === saved.id);
  return {
    ...set,
    signatures: exists
      ? set.signatures.map((s) => (s.id === saved.id ? saved : s))
      : [...set.signatures, saved],
  };
}

/** The set after a signature was deleted: defaults that named it become none. */
export function withoutSignature(set: SignatureSet, id: string): SignatureSet {
  return {
    signatures: set.signatures.filter((s) => s.id !== id),
    defaults: set.defaults.map((d) => ({
      ...d,
      newId: d.newId === id ? null : d.newId,
      replyId: d.replyId === id ? null : d.replyId,
    })),
  };
}

/** The set with an account's defaults replaced. */
export function withDefaults(set: SignatureSet, defaults: SignatureDefaults): SignatureSet {
  return {
    ...set,
    defaults: [...set.defaults.filter((d) => d.accountId !== defaults.accountId), defaults],
  };
}

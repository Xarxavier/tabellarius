/**
 * Largest message (files and inline images, decoded) per account type. Mirrors
 * `IMAP_MAX_MESSAGE_BYTES` / `GRAPH_MAX_MESSAGE_BYTES` in `crates/tabellarius-mail/src/outgoing.rs`,
 * which enforces them; the composer checks first to answer at once.
 */
export const MAX_MESSAGE_BYTES: Readonly<Record<'imap' | 'microsoft', number>> = {
  imap: 25 * 1024 * 1024,
  microsoft: 35 * 1024 * 1024,
};

/** Most files per message (`MAX_ATTACHMENTS` in the engine). */
export const MAX_ATTACHMENTS = 100;

/** Largest image pasted into the text (kept inline as a `data:` URL until it is sent). */
export const MAX_INLINE_IMAGE_BYTES = 5 * 1024 * 1024;

/** Image types the editor embeds (the engine sends only these as inline parts). */
export const INLINE_IMAGE_TYPES: ReadonlySet<string> = new Set([
  'image/png',
  'image/jpeg',
  'image/gif',
  'image/webp',
]);

/** A file in the composer's list: staged in the engine (`id`) or still being read. */
export interface ComposerAttachment {
  /** Staged attachment id; empty while it is being staged. */
  readonly id: string;
  readonly name: string;
  readonly size: number;
  readonly contentType: string;
}

export type AttachRefusal = 'tooLarge' | 'tooMany';

export interface AttachPlan {
  readonly accepted: readonly File[];
  readonly refused: readonly { readonly file: File; readonly reason: AttachRefusal }[];
}

export function messageLimit(provider: 'imap' | 'microsoft' | undefined): number {
  return MAX_MESSAGE_BYTES[provider ?? 'imap'];
}

/**
 * Which of `files` fit next to what is already attached (`usedBytes`, `count`): files are taken
 * in order while the total stays within the account's limit.
 */
export function planAttach(
  files: readonly File[],
  usedBytes: number,
  count: number,
  limit: number,
): AttachPlan {
  const accepted: File[] = [];
  const refused: { file: File; reason: AttachRefusal }[] = [];
  let used = usedBytes;
  let n = count;
  for (const file of files) {
    if (n >= MAX_ATTACHMENTS) refused.push({ file, reason: 'tooMany' });
    else if (used + file.size > limit) refused.push({ file, reason: 'tooLarge' });
    else {
      accepted.push(file);
      used += file.size;
      n++;
    }
  }
  return { accepted, refused };
}

/** Bytes of the `data:` images in the editor's HTML (decoded size, approximately). */
export function inlineImageBytes(html: string): number {
  let total = 0;
  for (const match of html.matchAll(/src="data:image\/[a-z]+;base64,([^"]*)"/gi)) {
    total += Math.floor((match[1].length * 3) / 4);
  }
  return total;
}

/** "1.2 MB", "340 KB", "12 B" in the given locale. */
export function formatSize(bytes: number, locale: string): string {
  const units = ['B', 'KB', 'MB', 'GB'];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  const digits = unit === 0 || value >= 10 ? 0 : 1;
  return `${new Intl.NumberFormat(locale, { maximumFractionDigits: digits }).format(value)} ${units[unit]}`;
}

/** Reads a file as a `data:` URL (inline images). */
export function readAsDataUrl(file: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });
}

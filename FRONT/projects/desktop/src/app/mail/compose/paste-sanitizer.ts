/**
 * Sanitizes HTML pasted into the composer (from Word, web pages or other mail) before the editor
 * parses it. Allowlist only: a small set of formatting tags, `href` on links (http, https,
 * mailto), `src` on images (embedded `data:` images only) and a few inline styles with checked
 * values. Everything else is dropped (scripts, event handlers, frames, forms, SVG/MathML, remote
 * CSS) or unwrapped (unknown tags keep their text). Remote images are removed and counted so the
 * composer can say so; tracking pixels are removed silently.
 *
 * The editor parses the result again through its own schema (a second allowlist), and the HTML
 * that is sent is always serialized from the editor model, never from this string.
 */

export interface SanitizedPaste {
  readonly html: string;
  /** Remote (`http:`/`https:`/other) images removed. */
  readonly removedImages: number;
  /** Tracking pixels (tiny or hidden images) removed. */
  readonly removedTrackers: number;
}

/** Largest embedded image kept from a paste (base64 characters). */
export const MAX_PASTED_IMAGE_CHARS = 8 * 1024 * 1024;

/** Elements removed with everything inside them. */
const DROP = new Set([
  'script',
  'style',
  'iframe',
  'frame',
  'frameset',
  'object',
  'embed',
  'applet',
  'form',
  'input',
  'button',
  'select',
  'option',
  'textarea',
  'meta',
  'link',
  'base',
  'title',
  'head',
  'noscript',
  'template',
  'svg',
  'math',
  'video',
  'audio',
  'source',
  'track',
  'canvas',
  'map',
  'area',
  'xml',
  'portal',
  'dialog',
]);

/** Elements kept (their allowed attributes only); any other element is unwrapped. */
const KEEP = new Set([
  'p',
  'br',
  'span',
  'b',
  'strong',
  'i',
  'em',
  'u',
  's',
  'strike',
  'del',
  'ul',
  'ol',
  'li',
  'blockquote',
  'a',
  'img',
  'h1',
  'h2',
  'h3',
  'hr',
]);

/** Block containers turned into paragraphs (their text would otherwise run together). */
const AS_PARAGRAPH = new Set([
  'div',
  'section',
  'article',
  'header',
  'footer',
  'td',
  'th',
  'pre',
  'address',
  'center',
]);
const AS_HEADING: Readonly<Record<string, string>> = { h4: 'h3', h5: 'h3', h6: 'h3' };

const SAFE_LINK = /^(https?:|mailto:)/i;
const EMBEDDED_IMAGE = /^data:image\/(png|jpeg|gif|webp);base64,[a-z0-9+/=\s]+$/i;

/** Inline styles kept, with the values each may take. */
const STYLE_VALUES: Readonly<Record<string, RegExp>> = {
  color: /^(#[0-9a-f]{3,8}|rgba?\(\s*[\d.%\s,]+\)|[a-z]{3,20})$/i,
  'font-size':
    /^(\d{1,3}(\.\d{1,2})?(px|pt|em|rem|%)|xx-small|x-small|small|medium|large|x-large|xx-large)$/i,
  'font-weight': /^(bold|bolder|normal|[1-9]00)$/i,
  'font-style': /^(italic|normal)$/i,
  'text-decoration': /^(underline|line-through|none)(\s+(underline|line-through))?$/i,
  'text-decoration-line': /^(underline|line-through|none)(\s+(underline|line-through))?$/i,
};

/** Keeps the allowed declarations of a `style` attribute ("" when none is left). */
export function cleanStyle(style: string): string {
  const kept: string[] = [];
  for (const declaration of style.split(';')) {
    const colon = declaration.indexOf(':');
    if (colon < 0) continue;
    const name = declaration.slice(0, colon).trim().toLowerCase();
    const value = declaration
      .slice(colon + 1)
      .replace(/\s*!important\s*$/i, '')
      .trim();
    const pattern = STYLE_VALUES[name];
    if (pattern && pattern.test(value)) kept.push(`${name}: ${value}`);
  }
  return kept.join('; ');
}

/** A link target the composer keeps (http, https, mailto); `null` otherwise. */
export function safeHref(href: string): string | null {
  // Browsers ignore control characters and whitespace inside a scheme ("java\tscript:").
  const compact = href.replace(/[\u0000- \u007f-\u009f]/g, '');
  return SAFE_LINK.test(compact) ? href.trim() : null;
}

function isTracker(img: Element): boolean {
  const size = (name: string) => {
    const value = img.getAttribute(name);
    return value !== null && /^\s*[0-2](px)?\s*$/i.test(value);
  };
  const style = (img.getAttribute('style') ?? '').toLowerCase().replace(/\s/g, '');
  return (
    size('width') ||
    size('height') ||
    /(^|;)(display:none|visibility:hidden|opacity:0)/.test(style) ||
    /(^|;)(width|height):[0-2](px)?(;|$)/.test(style)
  );
}

interface Counts {
  removedImages: number;
  removedTrackers: number;
}

function rename(el: Element, tag: string): Element {
  const replacement = el.ownerDocument.createElement(tag);
  while (el.firstChild) replacement.appendChild(el.firstChild);
  el.replaceWith(replacement);
  return replacement;
}

function unwrap(el: Element): void {
  el.replaceWith(...Array.from(el.childNodes));
}

/** The marker of the composer's signature block (`<div data-signature="id">`). */
export const SIGNATURE_ATTRIBUTE = 'data-signature';
const SIGNATURE_ID = /^[A-Za-z0-9_-]{1,40}$/;

function isSignatureBlock(el: Element, keepSignatures: boolean): boolean {
  return (
    keepSignatures &&
    el.localName.toLowerCase() === 'div' &&
    SIGNATURE_ID.test(el.getAttribute(SIGNATURE_ATTRIBUTE) ?? '')
  );
}

function cleanElement(el: Element, counts: Counts, keepSignatures = false): void {
  const tag = el.localName.toLowerCase();
  if (DROP.has(tag) || el.namespaceURI !== 'http://www.w3.org/1999/xhtml') {
    el.remove();
    return;
  }
  // Children first: a removed or unwrapped child must not be skipped.
  for (const child of Array.from(el.children)) cleanElement(child, counts, keepSignatures);

  if (isSignatureBlock(el, keepSignatures)) {
    const id = el.getAttribute(SIGNATURE_ATTRIBUTE)!;
    for (const name of el.getAttributeNames()) el.removeAttribute(name);
    el.setAttribute(SIGNATURE_ATTRIBUTE, id);
    return;
  }

  if (tag === 'img') {
    const src = (el.getAttribute('src') ?? '').trim();
    if (isTracker(el)) {
      counts.removedTrackers++;
      el.remove();
      return;
    }
    if (!EMBEDDED_IMAGE.test(src) || src.length > MAX_PASTED_IMAGE_CHARS) {
      counts.removedImages++;
      el.remove();
      return;
    }
  }

  let target = el;
  if (AS_PARAGRAPH.has(tag)) target = rename(el, 'p');
  else if (AS_HEADING[tag]) target = rename(el, AS_HEADING[tag]);
  else if (!KEEP.has(tag)) {
    unwrap(el);
    return;
  }

  const keep: Record<string, string> = {};
  if (tag === 'a') {
    const href = safeHref(el.getAttribute('href') ?? '');
    if (!href) {
      unwrap(el);
      return;
    }
    keep['href'] = href;
  }
  if (tag === 'img') {
    keep['src'] = (el.getAttribute('src') ?? '').replace(/\s/g, '');
    const alt = el.getAttribute('alt');
    if (alt) keep['alt'] = alt.slice(0, 200);
  }
  const style = cleanStyle(el.getAttribute('style') ?? '');
  if (style && tag !== 'img') keep['style'] = style;

  for (const name of target.getAttributeNames()) target.removeAttribute(name);
  for (const [name, value] of Object.entries(keep)) target.setAttribute(name, value);
}

function removeComments(root: Node): void {
  const doc = root.ownerDocument ?? (root as Document);
  const walker = doc.createTreeWalker(root, 0x80 /* NodeFilter.SHOW_COMMENT */);
  const comments: Node[] = [];
  while (walker.nextNode()) comments.push(walker.currentNode);
  for (const comment of comments) comment.parentNode?.removeChild(comment);
}

/**
 * Sanitizes pasted HTML. The string is parsed into an inert document (`DOMParser`: no scripts
 * run, no resources load), cleaned, and serialized again.
 */
export function sanitizePastedHtml(
  html: string,
  parser: DOMParser = new DOMParser(),
  options: { readonly keepSignatureBlocks?: boolean } = {},
): SanitizedPaste {
  const doc = parser.parseFromString(html, 'text/html');
  const body = doc.body;
  const counts: Counts = { removedImages: 0, removedTrackers: 0 };
  if (!body) return { html: '', ...counts };
  removeComments(body);
  for (const child of Array.from(body.children))
    cleanElement(child, counts, options.keepSignatureBlocks === true);
  return { html: body.innerHTML, ...counts };
}

import { MessageBody } from '../models';

/** The editor's document as JSON (ProseMirror/TipTap `JSONContent`), without importing the editor. */
export interface DocNode {
  readonly type: string;
  readonly attrs?: Readonly<Record<string, unknown>>;
  readonly content?: readonly DocNode[];
  readonly text?: string;
  readonly marks?: readonly {
    readonly type: string;
    readonly attrs?: Readonly<Record<string, unknown>>;
  }[];
}

function textNode(text: string): DocNode[] {
  return text ? [{ type: 'text', text }] : [];
}

function paragraph(lines: readonly string[]): DocNode {
  const content = lines.flatMap((line, i) =>
    i === 0 ? textNode(line) : [{ type: 'hardBreak' }, ...textNode(line)],
  );
  return content.length ? { type: 'paragraph', content } : { type: 'paragraph' };
}

/** Plain text as a document: blank lines separate paragraphs, single line breaks stay. */
export function textToDoc(text: string): DocNode {
  const blocks = text.replace(/\r\n/g, '\n').split(/\n{2,}/);
  return { type: 'doc', content: blocks.map((block) => paragraph(block.split('\n'))) };
}

/** A sanitized message body (the reader's model) as paragraphs; disarmed links stay text. */
export function bodyToNodes(body: MessageBody): DocNode[] {
  return body.map((p) => {
    const content: DocNode[] = [];
    for (const inline of p.inlines) {
      if (inline.kind === 'lineBreak') content.push({ type: 'hardBreak' });
      else content.push(...textNode(inline.text));
    }
    return content.length ? { type: 'paragraph', content } : { type: 'paragraph' };
  });
}

/**
 * A reply or forward: room to write, then the header lines and the original, quoted. Built from
 * the reader's sanitized body, never from the original's HTML.
 */
export function quotedDoc(headerLines: readonly string[], body: MessageBody): DocNode {
  const quoted = bodyToNodes(body);
  return {
    type: 'doc',
    content: [
      { type: 'paragraph' },
      { type: 'paragraph' },
      paragraph(headerLines),
      { type: 'blockquote', content: quoted.length ? quoted : [{ type: 'paragraph' }] },
    ],
  };
}

function inlineText(nodes: readonly DocNode[] = []): string {
  let out = '';
  for (const node of nodes) {
    if (node.type === 'hardBreak') out += '\n';
    else if (node.type === 'image') out += `[${String(node.attrs?.['alt'] || 'image')}]`;
    else if (node.type === 'text') {
      const text = node.text ?? '';
      const link = node.marks?.find((m) => m.type === 'link');
      const href = link ? String(link.attrs?.['href'] ?? '') : '';
      const shown = href.replace(/^mailto:/i, '');
      out += href && shown !== text ? `${text} <${href}>` : text;
    } else out += inlineText(node.content);
  }
  return out;
}

function prefixLines(text: string, first: string, rest: string): string {
  return text
    .split('\n')
    .map((line, i) => (i === 0 ? first : rest) + line)
    .join('\n');
}

function blockText(node: DocNode): string {
  switch (node.type) {
    case 'paragraph':
    case 'heading':
      return inlineText(node.content);
    case 'blockquote':
      return prefixLines(blocksText(node.content), '> ', '> ').replace(/^> $/gm, '>');
    case 'bulletList':
      return (node.content ?? [])
        .map((item) => prefixLines(blocksText(item.content, '\n'), '- ', '  '))
        .join('\n');
    case 'orderedList': {
      const start = Number(node.attrs?.['start'] ?? 1) || 1;
      return (node.content ?? [])
        .map((item, i) => {
          const marker = `${start + i}. `;
          return prefixLines(blocksText(item.content, '\n'), marker, ' '.repeat(marker.length));
        })
        .join('\n');
    }
    case 'horizontalRule':
      return '---';
    default:
      return node.content ? blocksText(node.content) : inlineText([node]);
  }
}

function blocksText(nodes: readonly DocNode[] = [], separator = '\n\n'): string {
  return nodes.map(blockText).join(separator);
}

/** The plain-text alternative of the editor's document (sent with the HTML). */
export function docToText(doc: DocNode): string {
  return blocksText(doc.content)
    .replace(/\n{3,}/g, '\n\n')
    .trim();
}

/** Which default signature a composer starts with: a new message, or a reply or forward. */
export type SignatureUse = 'new' | 'reply';

/**
 * The document with a signature block: at the end of a new message, or (Outlook style) right
 * under the line the reply is written on, above the quoted original. An existing signature block
 * is replaced in place.
 */
export function withSignatureNode(doc: DocNode, signature: DocNode, use: SignatureUse): DocNode {
  const content = [...(doc.content ?? [])];
  const existing = content.findIndex((n) => n.type === 'signature');
  if (existing >= 0) content[existing] = signature;
  else if (use === 'reply' && content.length > 1) content.splice(1, 0, signature);
  else content.push(signature);
  return { ...doc, content };
}

/** The document without its signature block(s). */
export function withoutSignatureNodes(doc: DocNode): DocNode {
  return { ...doc, content: (doc.content ?? []).filter((n) => n.type !== 'signature') };
}

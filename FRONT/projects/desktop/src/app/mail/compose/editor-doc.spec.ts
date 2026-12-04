import {
  bodyToNodes,
  docToText,
  quotedDoc,
  textToDoc,
  withoutSignatureNodes,
  withSignatureNode,
} from './editor-doc';

describe('editor documents', () => {
  const signature = {
    type: 'signature',
    attrs: { id: 's1' },
    content: [{ type: 'paragraph', content: [{ type: 'text', text: 'Ana Example' }] }],
  };

  it('puts the signature at the end of a new message', () => {
    const doc = withSignatureNode(textToDoc('Hello'), signature, 'new');
    expect(doc.content?.map((n) => n.type)).toEqual(['paragraph', 'signature']);
    expect(docToText(doc)).toBe('Hello\n\nAna Example');
  });

  it('puts the signature of a reply or forward above the quoted original', () => {
    const quoted = quotedDoc(['From: Bo'], [{ inlines: [{ kind: 'text', text: 'Original' }] }]);
    const doc = withSignatureNode(quoted, signature, 'reply');
    expect(doc.content?.map((n) => n.type)).toEqual([
      'paragraph',
      'signature',
      'paragraph',
      'paragraph',
      'blockquote',
    ]);
    // The plain-text alternative carries the signature text too.
    expect(docToText(doc)).toBe('Ana Example\n\nFrom: Bo\n\n> Original');
  });

  it('replaces an existing signature in place and can leave it out', () => {
    const doc = withSignatureNode(textToDoc('Hi'), signature, 'new');
    const other = { ...signature, attrs: { id: 's2' } };
    const swapped = withSignatureNode(doc, other, 'reply');
    expect(swapped.content?.filter((n) => n.type === 'signature')).toEqual([other]);
    expect(swapped.content?.[1]).toBe(other);
    expect(docToText(withoutSignatureNodes(swapped))).toBe('Hi');
  });

  it('turns plain text into paragraphs and line breaks', () => {
    expect(textToDoc('Hi\nthere\n\nBye')).toEqual({
      type: 'doc',
      content: [
        {
          type: 'paragraph',
          content: [
            { type: 'text', text: 'Hi' },
            { type: 'hardBreak' },
            { type: 'text', text: 'there' },
          ],
        },
        { type: 'paragraph', content: [{ type: 'text', text: 'Bye' }] },
      ],
    });
    expect(textToDoc('')).toEqual({ type: 'doc', content: [{ type: 'paragraph' }] });
  });

  it('quotes the reader’s sanitized body, links as plain text', () => {
    const doc = quotedDoc(
      ['— On Monday, Ana wrote:'],
      [
        {
          inlines: [
            { kind: 'text', text: 'Hello' },
            { kind: 'lineBreak' },
            { kind: 'blockedLink', text: 'https://evil.example' },
          ],
        },
        { inlines: [] },
      ],
    );
    expect(doc.content?.[3]).toEqual({
      type: 'blockquote',
      content: [
        {
          type: 'paragraph',
          content: [
            { type: 'text', text: 'Hello' },
            { type: 'hardBreak' },
            { type: 'text', text: 'https://evil.example' },
          ],
        },
        { type: 'paragraph' },
      ],
    });
    expect(JSON.stringify(doc)).not.toContain('link');
    expect(bodyToNodes([])).toEqual([]);
  });

  it('derives the plain-text alternative from the document', () => {
    const doc = {
      type: 'doc',
      content: [
        {
          type: 'paragraph',
          content: [
            { type: 'text', text: 'Bold', marks: [{ type: 'bold' }] },
            { type: 'text', text: ' and ' },
            {
              type: 'text',
              text: 'site',
              marks: [{ type: 'link', attrs: { href: 'https://example.com' } }],
            },
            { type: 'text', text: ' ' },
            {
              type: 'text',
              text: 'a@example.com',
              marks: [{ type: 'link', attrs: { href: 'mailto:a@example.com' } }],
            },
          ],
        },
        {
          type: 'bulletList',
          content: [
            {
              type: 'listItem',
              content: [{ type: 'paragraph', content: [{ type: 'text', text: 'one' }] }],
            },
            {
              type: 'listItem',
              content: [
                {
                  type: 'paragraph',
                  content: [
                    { type: 'text', text: 'two' },
                    { type: 'hardBreak' },
                    { type: 'text', text: 'more' },
                  ],
                },
              ],
            },
          ],
        },
        {
          type: 'orderedList',
          attrs: { start: 3 },
          content: [
            {
              type: 'listItem',
              content: [{ type: 'paragraph', content: [{ type: 'text', text: 'three' }] }],
            },
          ],
        },
        {
          type: 'blockquote',
          content: [
            { type: 'paragraph', content: [{ type: 'text', text: 'quoted' }] },
            { type: 'paragraph', content: [{ type: 'text', text: 'again' }] },
          ],
        },
        {
          type: 'paragraph',
          content: [{ type: 'image', attrs: { src: 'data:image/png;base64,AA', alt: 'chart' } }],
        },
      ],
    };
    expect(docToText(doc)).toBe(
      'Bold and site <https://example.com> a@example.com\n\n- one\n- two\n  more\n\n3. three\n\n> quoted\n>\n> again\n\n[chart]',
    );
  });
});

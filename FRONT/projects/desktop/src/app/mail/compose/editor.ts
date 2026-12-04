/**
 * The composer's rich text editor (TipTap over ProseMirror), loaded on demand by the compose
 * view so the editor stays out of the initial bundle.
 *
 * Only what the schema knows survives: paragraphs, headings 1–3, bold/italic/underline/strike,
 * text color and size, lists, quotes, http(s)/mailto links and embedded images (`data:` PNG,
 * JPEG, GIF or WebP). Pasted HTML is sanitized first (`paste-sanitizer.ts`) and then parsed
 * through this schema; the HTML that is sent is serialized from the editor model.
 */
import {
  Editor,
  Extension,
  generateJSON,
  getHTMLFromFragment,
  JSONContent,
  mergeAttributes,
  Node,
} from '@tiptap/core';
import Image from '@tiptap/extension-image';
import { Color, FontSize, TextStyle } from '@tiptap/extension-text-style';
import { Placeholder } from '@tiptap/extensions';
import StarterKit from '@tiptap/starter-kit';

import { INLINE_IMAGE_TYPES, MAX_INLINE_IMAGE_BYTES, readAsDataUrl } from './attachments';
import {
  DocNode,
  docToText,
  SignatureUse,
  withoutSignatureNodes,
  withSignatureNode,
} from './editor-doc';
import { safeHref, sanitizePastedHtml, SIGNATURE_ATTRIBUTE } from './paste-sanitizer';

const EMBEDDED_IMAGE = /^data:image\/(png|jpeg|gif|webp);base64,/i;

/** What the toolbar shows as active at the cursor. */
export interface FormatState {
  readonly bold: boolean;
  readonly italic: boolean;
  readonly underline: boolean;
  readonly strike: boolean;
  readonly bulletList: boolean;
  readonly orderedList: boolean;
  readonly blockquote: boolean;
  /** The link at the cursor, if any. */
  readonly link: string | null;
  readonly color: string | null;
  readonly fontSize: string | null;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
}

export type FormatCommand =
  | 'bold'
  | 'italic'
  | 'underline'
  | 'strike'
  | 'bulletList'
  | 'orderedList'
  | 'blockquote'
  | 'clear'
  | 'undo'
  | 'redo';

/** A signature as the editor shows it (`html` sanitized by the desktop side). */
export interface EditorSignature {
  readonly id: string;
  readonly html: string;
}

export interface ComposerEditorOptions {
  readonly element: HTMLElement;
  /** A document (new message, reply, forward) or HTML (a draft saved by this editor). */
  readonly content: DocNode | string;
  /**
   * A signature to start a new document with (ignored for HTML content): at the end of a new
   * message, above the quoted original of a reply or forward.
   */
  readonly signature?: { readonly value: EditorSignature; readonly use: SignatureUse } | null;
  readonly placeholder: string;
  /** Accessible name of the editable area. */
  readonly label: string;
  readonly onChange: () => void;
  readonly onState: (state: FormatState) => void;
  /** Ctrl+K: the composer opens its link field. */
  readonly onLinkRequest: () => void;
  /** Files pasted (other than images) or dropped: the composer attaches them. */
  readonly onFiles: (files: File[]) => void;
  /** Remote images removed from a paste (tracking pixels are not counted). */
  readonly onRemoteImagesRemoved: (count: number) => void;
  /** Pasted images too large to embed: the composer attaches them instead. */
  readonly onImageTooLarge: (files: File[]) => void;
}

/** Images only from embedded data (never fetched from anywhere). */
const SafeImage = Image.extend({
  parseHTML() {
    return [
      {
        tag: 'img[src]',
        getAttrs: (el) =>
          EMBEDDED_IMAGE.test((el as HTMLElement).getAttribute('src') ?? '') ? null : false,
      },
    ];
  },
});

/**
 * The signature block: `<div data-signature="id">` around the signature's own blocks. Only the
 * composer's own drafts keep the marker when reopened; pasted HTML never has it.
 */
const SignatureBlock = Node.create({
  name: 'signature',
  group: 'block',
  content: 'block+',
  defining: true,
  addAttributes() {
    return {
      id: {
        default: null,
        parseHTML: (el) => el.getAttribute(SIGNATURE_ATTRIBUTE),
        renderHTML: (attrs) => ({ [SIGNATURE_ATTRIBUTE]: attrs['id'] }),
      },
    };
  },
  parseHTML() {
    return [{ tag: `div[${SIGNATURE_ATTRIBUTE}]` }];
  },
  renderHTML({ HTMLAttributes }) {
    return ['div', mergeAttributes(HTMLAttributes, { class: 'c-signature' }), 0];
  },
});

/** The signature's HTML wrapped in its block, sanitized again on the way in. */
function signatureHtml(signature: EditorSignature): string {
  const id = signature.id.replace(/[^A-Za-z0-9_-]/g, '').slice(0, 40);
  return `<div ${SIGNATURE_ATTRIBUTE}="${id}">${sanitizePastedHtml(signature.html).html || '<p></p>'}</div>`;
}

function isImage(file: File): boolean {
  return INLINE_IMAGE_TYPES.has(file.type);
}

export class ComposerEditor {
  private readonly editor: Editor;
  private readonly extensions: Parameters<typeof generateJSON>[1];

  constructor(private readonly options: ComposerEditorOptions) {
    const shortcuts = Extension.create({
      name: 'composerShortcuts',
      // Before the starter kit's own bindings (Ctrl+Enter would otherwise insert a line break).
      priority: 1000,
      addKeyboardShortcuts: () => ({
        // Ctrl+Enter sends: the composer handles it; the editor must not insert a line break.
        'Mod-Enter': () => true,
        'Mod-k': () => {
          options.onLinkRequest();
          return true;
        },
        // Outlook's "clear formatting".
        'Mod-Space': () => this.run('clear'),
      }),
    });
    const extensions = [
      StarterKit.configure({
        code: false,
        codeBlock: false,
        heading: { levels: [1, 2, 3] },
        link: {
          openOnClick: false,
          autolink: true,
          linkOnPaste: true,
          defaultProtocol: 'https',
          protocols: ['mailto'],
          isAllowedUri: (url) => safeHref(url) !== null,
          HTMLAttributes: { rel: 'noopener noreferrer nofollow', target: null, class: null },
        },
      }),
      TextStyle,
      Color,
      FontSize,
      SafeImage.configure({ inline: true, allowBase64: true }),
      SignatureBlock,
      Placeholder.configure({ placeholder: options.placeholder }),
      shortcuts,
    ];
    this.extensions = extensions;
    let content: JSONContent | string;
    if (typeof options.content === 'string') {
      content = sanitizePastedHtml(options.content, undefined, { keepSignatureBlocks: true }).html;
    } else if (options.signature) {
      content = withSignatureNode(
        options.content,
        this.signatureNode(options.signature.value),
        options.signature.use,
      ) as JSONContent;
    } else {
      content = options.content as JSONContent;
    }
    this.editor = new Editor({
      element: options.element,
      content,
      extensions,
      editorProps: {
        attributes: {
          'aria-label': options.label,
          'aria-multiline': 'true',
          role: 'textbox',
          spellcheck: 'true',
          class: 'c-editor',
        },
        transformPastedHTML: (html) => {
          const result = sanitizePastedHtml(html);
          if (result.removedImages > 0) options.onRemoteImagesRemoved(result.removedImages);
          return result.html;
        },
        handlePaste: (_view, event) => {
          const data = event.clipboardData;
          const files = Array.from(data?.files ?? []);
          // Text or HTML wins over the picture of it some apps (Word, browsers) add.
          if (
            !files.length ||
            data?.types.includes('text/html') ||
            data?.types.includes('text/plain')
          )
            return false;
          const inline = files.filter((f) => isImage(f) && f.size <= MAX_INLINE_IMAGE_BYTES);
          const large = files.filter((f) => isImage(f) && f.size > MAX_INLINE_IMAGE_BYTES);
          const others = files.filter((f) => !isImage(f));
          if (inline.length) void this.insertImages(inline);
          if (large.length) options.onImageTooLarge(large);
          if (others.length) options.onFiles(others);
          return true;
        },
        // Files dropped on the text are attached by the composer (its drop zone covers the text).
        handleDrop: (_view, event, _slice, moved) =>
          !moved && !!(event as DragEvent).dataTransfer?.files.length,
      },
      onUpdate: () => {
        options.onChange();
        this.emitState();
      },
      onSelectionUpdate: () => this.emitState(),
      onTransaction: () => this.emitState(),
    });
    this.emitState();
  }

  private emitState(): void {
    const e = this.editor;
    const style = e.getAttributes('textStyle');
    this.options.onState({
      bold: e.isActive('bold'),
      italic: e.isActive('italic'),
      underline: e.isActive('underline'),
      strike: e.isActive('strike'),
      bulletList: e.isActive('bulletList'),
      orderedList: e.isActive('orderedList'),
      blockquote: e.isActive('blockquote'),
      link: e.isActive('link') ? String(e.getAttributes('link')['href'] ?? '') : null,
      color: typeof style['color'] === 'string' ? style['color'] : null,
      fontSize: typeof style['fontSize'] === 'string' ? style['fontSize'] : null,
      canUndo: e.can().undo(),
      canRedo: e.can().redo(),
    });
  }

  run(command: FormatCommand): boolean {
    const chain = this.editor.chain().focus();
    switch (command) {
      case 'bold':
        return chain.toggleBold().run();
      case 'italic':
        return chain.toggleItalic().run();
      case 'underline':
        return chain.toggleUnderline().run();
      case 'strike':
        return chain.toggleStrike().run();
      case 'bulletList':
        return chain.toggleBulletList().run();
      case 'orderedList':
        return chain.toggleOrderedList().run();
      case 'blockquote':
        return chain.toggleBlockquote().run();
      case 'clear':
        return chain.unsetAllMarks().clearNodes().run();
      case 'undo':
        return chain.undo().run();
      case 'redo':
        return chain.redo().run();
    }
  }

  setColor(color: string | null): void {
    const chain = this.editor.chain().focus();
    (color ? chain.setColor(color) : chain.unsetColor()).run();
  }

  setFontSize(size: string | null): void {
    const chain = this.editor.chain().focus();
    (size ? chain.setFontSize(size) : chain.unsetFontSize()).run();
  }

  /** Sets (or with `null` removes) the link on the selection or the link at the cursor. */
  setLink(href: string | null, text?: string): boolean {
    const chain = this.editor.chain().focus().extendMarkRange('link');
    if (!href) return chain.unsetLink().run();
    const safe = safeHref(/^[a-z][a-z0-9+.-]*:/i.test(href) ? href : `https://${href}`);
    if (!safe) return false;
    if (this.editor.state.selection.empty && text) {
      return chain
        .insertContent({ type: 'text', text, marks: [{ type: 'link', attrs: { href: safe } }] })
        .run();
    }
    return chain.setLink({ href: safe }).run();
  }

  /** Embeds images (pasted from the clipboard) at the cursor. */
  async insertImages(files: readonly File[]): Promise<void> {
    for (const file of files) {
      const src = await readAsDataUrl(file);
      if (!EMBEDDED_IMAGE.test(src)) continue;
      this.editor.chain().focus().setImage({ src, alt: file.name }).run();
    }
  }

  /** A signature as a block node of this schema. */
  private signatureNode(signature: EditorSignature): DocNode {
    const doc = generateJSON(signatureHtml(signature), this.extensions) as DocNode;
    return doc.content?.find((n) => n.type === 'signature') ?? { type: 'paragraph' };
  }

  /** The signature block in the message, or `null` (its HTML as the editor serializes it). */
  signature(): EditorSignature | null {
    let found: EditorSignature | null = null;
    this.editor.state.doc.descendants((node) => {
      if (found) return false;
      if (node.type.name !== 'signature') return true;
      found = {
        id: String(node.attrs['id'] ?? ''),
        html: getHTMLFromFragment(node.content, this.editor.schema),
      };
      return false;
    });
    return found;
  }

  /**
   * Inserts, replaces or (with `null`) removes the signature block: a new one goes at the end
   * of a new message, or above the quoted original of a reply or forward.
   */
  setSignature(signature: EditorSignature | null, use: SignatureUse): void {
    const { doc } = this.editor.state;
    let range: { from: number; to: number } | null = null;
    doc.forEach((node, offset) => {
      if (!range && node.type.name === 'signature')
        range = { from: offset, to: offset + node.nodeSize };
    });
    const chain = this.editor.chain();
    if (range) {
      const { from, to } = range;
      if (signature)
        chain.insertContentAt({ from, to }, this.signatureNode(signature) as JSONContent);
      else chain.deleteRange({ from, to });
    } else if (signature) {
      const first = doc.firstChild;
      const at = use === 'reply' && first && doc.childCount > 1 ? first.nodeSize : doc.content.size;
      chain.insertContentAt(at, this.signatureNode(signature) as JSONContent);
    }
    chain.run();
  }

  /** The plain text without the signature block (is anything written besides it?). */
  textWithoutSignature(): string {
    return docToText(withoutSignatureNodes(this.editor.getJSON() as DocNode));
  }

  /** HTML serialized from the editor model (what is saved and sent). */
  html(): string {
    return this.editor.isEmpty ? '' : this.editor.getHTML();
  }

  /** The plain-text alternative. */
  text(): string {
    return docToText(this.editor.getJSON() as DocNode);
  }

  get isEmpty(): boolean {
    return this.editor.isEmpty;
  }

  focus(position: 'start' | 'end' = 'start'): void {
    this.editor.commands.focus(position);
  }

  destroy(): void {
    this.editor.destroy();
  }
}

export function createComposerEditor(options: ComposerEditorOptions): ComposerEditor {
  return new ComposerEditor(options);
}

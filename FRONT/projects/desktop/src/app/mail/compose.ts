import {
  afterNextRender,
  ChangeDetectionStrategy,
  Component,
  computed,
  DestroyRef,
  ElementRef,
  inject,
  input,
  OnInit,
  signal,
  viewChild,
} from '@angular/core';
import { Icon, ToastService } from '@tab/ui';

import { I18n, MessageKey, TPipe } from '../i18n';
import { ComposeRequest, ShellState } from '../shell/shell-state';
import {
  ComposerAttachment,
  formatSize,
  inlineImageBytes,
  messageLimit,
  planAttach,
} from './compose/attachments';
import { DraftAutosaver } from './compose/draft-autosaver';
import type { ComposerEditor, EditorSignature, FormatCommand, FormatState } from './compose/editor';
import { DocNode, quotedDoc, SignatureUse, textToDoc } from './compose/editor-doc';
import { RecipientField } from './compose/recipient-field';
import { formatRecipients, knownAddresses, parseRecipients, Recipient } from './compose/recipients';
import { Draft, MailStore, ReplyRef, StagedAttachment } from './mail-store';
import { MailboxView } from './mailbox-view';
import {
  defaultSignature,
  EMPTY_SIGNATURES,
  Signature,
  SignatureSet,
  signaturesOf,
} from './signatures/signatures';

/**
 * Window titles the shell and the reading pane pass in English (`ComposeRequest.title`); shown
 * in the active language. Titles passed already localized are shown as they are.
 */
const TITLES: Readonly<Record<string, MessageKey>> = {
  'New message': 'mail.compose.title.new',
  Reply: 'mail.compose.title.reply',
  'Reply all': 'mail.compose.title.replyAll',
  Forward: 'mail.compose.title.forward',
  Draft: 'mail.compose.title.draft',
};

/** Font sizes offered by the toolbar (`null`: the default size). */
const SIZES: readonly { readonly key: MessageKey; readonly value: string | null }[] = [
  { key: 'mail.compose.size.small', value: '12px' },
  { key: 'mail.compose.size.normal', value: null },
  { key: 'mail.compose.size.large', value: '18px' },
  { key: 'mail.compose.size.huge', value: '24px' },
];

/** Text colors offered by the toolbar. */
const COLORS: readonly string[] = [
  '#c00000',
  '#e36c09',
  '#9a7d0a',
  '#2e7d32',
  '#00838f',
  '#1f5fbf',
  '#6a3fb5',
  '#7f7f7f',
];

const EMPTY_STATE: FormatState = {
  bold: false,
  italic: false,
  underline: false,
  strike: false,
  bulletList: false,
  orderedList: false,
  blockquote: false,
  link: null,
  color: null,
  fontSize: null,
  canUndo: false,
  canRedo: false,
};

/** A file in the list: staged (`id`) or still being added (`id` empty). */
interface ListedFile extends ComposerAttachment {
  readonly key: number;
}

/**
 * The composer: new message, reply, forward or draft, in the reading pane (or maximized). Rich
 * text (TipTap, loaded on demand), recipients as chips with suggestions from local mail, files
 * attached by button, drop or paste, and a draft saved automatically while writing.
 */
@Component({
  selector: 'tab-compose',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, RecipientField, TPipe],
  host: {
    role: 'region',
    'aria-labelledby': 'c-title',
    '[class.maximized]': 'maximized()',
    '[class.dragging]': 'dragging()',
    '(keydown)': 'onKeydown($event)',
    '(dragenter)': 'onDragEnter($event)',
    '(dragover)': 'onDragOver($event)',
    '(dragleave)': 'onDragLeave($event)',
    '(drop)': 'onDrop($event)',
  },
  templateUrl: './compose.html',
  styleUrl: './compose.css',
})
export class Compose implements OnInit {
  readonly request = input.required<ComposeRequest>();
  protected readonly store = inject(MailStore);
  private readonly shell = inject(ShellState);
  private readonly view = inject(MailboxView);
  private readonly toasts = inject(ToastService);
  private readonly i18n = inject(I18n);

  protected readonly sizes = SIZES;
  protected readonly colors = COLORS;

  protected readonly accountId = signal('');
  protected readonly to = signal<readonly Recipient[]>([]);
  protected readonly cc = signal<readonly Recipient[]>([]);
  protected readonly bcc = signal<readonly Recipient[]>([]);
  protected readonly showCc = signal(false);
  protected readonly showBcc = signal(false);
  protected readonly subject = signal('');
  protected readonly files = signal<readonly ListedFile[]>([]);
  protected readonly format = signal<FormatState>(EMPTY_STATE);
  protected readonly editorReady = signal(false);
  protected readonly maximized = signal(false);
  protected readonly dragging = signal(false);
  protected readonly confirmClose = signal(false);
  protected readonly linkOpen = signal(false);
  protected readonly linkText = signal('');
  protected readonly linkError = signal(false);
  protected readonly colorOpen = signal(false);
  protected readonly notice = signal<string | null>(null);
  protected readonly error = signal<string | null>(null);
  protected readonly saveState = signal<'idle' | 'saving' | 'saved'>('idle');
  protected readonly forwardOffered = signal(false);
  /** The signature picker is open. */
  protected readonly signatureOpen = signal(false);
  /** The signature block's id in the message (`null`: none). */
  protected readonly signatureId = signal<string | null>(null);
  /** The From account's signatures (the picker's choices). */
  protected readonly accountSignatures = computed(() =>
    signaturesOf(this.store.signatures(), this.accountId()),
  );

  protected readonly title = computed(() => {
    const title = this.request().title;
    const key = TITLES[title];
    return key ? this.i18n.t(key) : title;
  });
  protected readonly account = computed(() =>
    this.store.accounts().find((a) => a.id === this.accountId()),
  );
  /** Why the chosen From account can't send, or `null`. */
  protected readonly sendBlocked = computed(() =>
    this.account()?.canSend === false ? this.i18n.t('mail.compose.cannotSend') : null,
  );
  protected readonly known = computed(() =>
    knownAddresses(
      this.store.messages(),
      this.store.accounts().map((a) => a.email),
    ),
  );
  protected readonly uploading = computed(() => this.files().some((f) => !f.id));
  private readonly limit = computed(() => messageLimit(this.account()?.provider));

  private readonly editorHost = viewChild.required<ElementRef<HTMLElement>>('editorHost');
  private readonly toField = viewChild.required<RecipientField>('toField');
  private readonly ccField = viewChild<RecipientField>('ccField');
  private readonly bccField = viewChild<RecipientField>('bccField');
  private readonly linkInput = viewChild<ElementRef<HTMLInputElement>>('linkInput');
  private readonly fileInput = viewChild.required<ElementRef<HTMLInputElement>>('fileInput');

  private editor: ComposerEditor | null = null;
  private autosaver!: DraftAutosaver;
  private dragDepth = 0;
  private fileKey = 0;
  private closed = false;
  /** HTML to start from, once known (request, saved draft content). */
  private initialHtml: string | null = null;
  /** A reply or forward: the original, so the message is sent in its thread. */
  private replyTo: ReplyRef | null = null;
  /** Which default signature applies: a new message, or a reply or forward. */
  private signatureUse: SignatureUse = 'new';
  /**
   * The signature block as it was inserted (automatically or from the picker). While the
   * message still has exactly this, changing the From account swaps it for that account's
   * default; once the user edited or removed it, it stays as it is.
   */
  private pristineSignature: EditorSignature | null = null;

  constructor() {
    afterNextRender(() => void this.loadEditor());
    inject(DestroyRef).onDestroy(() => this.onDestroy());
  }

  ngOnInit(): void {
    const r = this.request();
    const scope = this.view.scope();
    this.accountId.set(
      r.accountId ?? (scope !== 'all' ? scope : (this.store.accounts()[0]?.id ?? '')),
    );
    this.to.set(parseRecipients(r.to ?? ''));
    this.cc.set(parseRecipients(r.cc ?? ''));
    this.bcc.set(parseRecipients(r.bcc ?? ''));
    this.showCc.set(this.cc().length > 0);
    this.showBcc.set(this.bcc().length > 0);
    this.subject.set(r.subject ?? '');
    this.files.set((r.attachments ?? []).map((a) => this.listed(a)));
    this.forwardOffered.set(!!r.forwardOf);
    this.initialHtml = r.html ?? null;
    this.replyTo = r.replyTo ?? null;
    this.autosaver = new DraftAutosaver((draft) => this.persist(draft), r.draftId);
  }

  private listed(a: StagedAttachment): ListedFile {
    return { ...a, key: ++this.fileKey };
  }

  // ---- editor ------------------------------------------------------------------------------

  private async startContent(): Promise<DocNode | string> {
    const r = this.request();
    if (this.initialHtml !== null) return this.initialHtml;
    if (r.draftId) {
      try {
        const saved = await this.store.draftContent(r.draftId);
        if (saved.bcc && !this.bcc().length) {
          this.bcc.set(parseRecipients(saved.bcc));
          this.showBcc.set(true);
        }
        if (!this.files().length) this.files.set(saved.attachments.map((a) => this.listed(a)));
        if (saved.replyTo && !this.replyTo) this.replyTo = saved.replyTo;
        if (saved.html) return saved.html;
      } catch {
        // The text the draft was listed with is used instead.
      }
    }
    if (r.quote) return quotedDoc(r.quote.header, r.quote.body);
    return textToDoc(r.text ?? '');
  }

  private async loadSignatures(): Promise<SignatureSet> {
    try {
      return await this.store.loadSignatures();
    } catch {
      // Without its signatures the composer still works.
      return EMPTY_SIGNATURES;
    }
  }

  private async loadEditor(): Promise<void> {
    const [{ createComposerEditor }, content, signatures] = await Promise.all([
      import('./compose/editor'),
      this.startContent(),
      this.loadSignatures(),
    ]);
    if (this.closed) return;
    this.signatureUse = this.request().quote || this.replyTo ? 'reply' : 'new';
    // A new message, reply or forward starts with the account's default; a draft keeps its own
    // (also when its saved HTML is missing or cannot be read).
    const start =
      typeof content === 'string' || this.request().draftId
        ? null
        : defaultSignature(signatures, this.accountId(), this.signatureUse);
    this.editor = createComposerEditor({
      element: this.editorHost().nativeElement,
      content,
      signature: start ? { value: start, use: this.signatureUse } : null,
      placeholder: this.i18n.t('mail.compose.placeholder'),
      label: this.i18n.t('mail.compose.message'),
      onChange: () => this.changed(),
      onState: (state) => this.format.set(state),
      onLinkRequest: () => this.openLink(),
      onFiles: (files) => void this.attach(files),
      onImageTooLarge: (files) => {
        for (const f of files)
          this.toasts.show(this.i18n.t('mail.toast.imageAttached', { file: f.name }));
        void this.attach(files);
      },
      onRemoteImagesRemoved: (n) =>
        this.notice.set(this.i18n.t('mail.compose.remoteImagesRemoved', { n })),
    });
    this.editorReady.set(true);
    this.notePristineSignature();
    // Opening an existing draft is not a change.
    if (this.request().draftId) this.autosaver.markSaved(this.draft());
    if (this.to().length) this.editor.focus('start');
    else this.toField().focus();
  }

  protected run(command: FormatCommand): void {
    this.editor?.run(command);
  }

  protected setSize(event: Event): void {
    const value = (event.target as HTMLSelectElement).value;
    this.editor?.setFontSize(value || null);
  }

  protected setColor(color: string | null): void {
    this.colorOpen.set(false);
    this.editor?.setColor(color);
  }

  protected openLink(): void {
    this.linkText.set(this.format().link ?? '');
    this.linkError.set(false);
    this.linkOpen.set(true);
    setTimeout(() => this.linkInput()?.nativeElement.select());
  }

  protected applyLink(): void {
    const href = this.linkText().trim();
    if (!href) {
      this.removeLink();
      return;
    }
    if (!this.editor?.setLink(href, href)) {
      this.linkError.set(true);
      return;
    }
    this.linkOpen.set(false);
  }

  protected removeLink(): void {
    this.editor?.setLink(null);
    this.linkOpen.set(false);
  }

  protected onLinkKeydown(event: KeyboardEvent): void {
    if (event.key === 'Enter') {
      event.preventDefault();
      this.applyLink();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      this.linkOpen.set(false);
      this.editor?.focus('end');
    }
  }

  // ---- draft -------------------------------------------------------------------------------

  protected value(event: Event): string {
    return (event.target as HTMLInputElement).value;
  }

  protected changed(): void {
    this.error.set(null);
    this.autosaver.schedule(() => this.draft());
  }

  protected setAccount(id: string): void {
    const unedited = this.signatureUnedited();
    this.accountId.set(id);
    if (unedited && this.editor) {
      const next = defaultSignature(this.store.signatures(), id, this.signatureUse);
      this.editor.setSignature(next, this.signatureUse);
      this.notePristineSignature();
    }
    this.changed();
  }

  // ---- signature ---------------------------------------------------------------------------

  private notePristineSignature(): void {
    this.pristineSignature = this.editor?.signature() ?? null;
    this.signatureId.set(this.pristineSignature?.id ?? null);
  }

  /** The message still has the signature block exactly as it was inserted (or none). */
  private signatureUnedited(): boolean {
    const now = this.editor?.signature() ?? null;
    const was = this.pristineSignature;
    return now === null || was === null ? now === was : now.id === was.id && now.html === was.html;
  }

  /** The picker: inserts, replaces or (with `null`) removes the signature block. */
  protected pickSignature(signature: Signature | null): void {
    this.signatureOpen.set(false);
    if (!this.editor) return;
    this.editor.setSignature(signature, this.signatureUse);
    this.notePristineSignature();
    this.changed();
  }

  protected onSignatureMenuKeydown(event: KeyboardEvent): void {
    if (event.key !== 'Escape') return;
    event.preventDefault();
    event.stopPropagation();
    this.signatureOpen.set(false);
  }

  private commitFields(): void {
    this.toField().commit();
    this.ccField()?.commit();
    this.bccField()?.commit();
  }

  private draft(): Draft {
    const html = this.editor ? this.editor.html() : (this.initialHtml ?? '');
    const text = this.editor ? this.editor.text() : (this.request().text ?? '');
    return {
      draftId: this.autosaver.id,
      accountId: this.accountId(),
      to: formatRecipients(this.to()),
      cc: formatRecipients(this.cc()),
      bcc: formatRecipients(this.bcc()),
      subject: this.subject().trim(),
      text,
      ...(html ? { html } : {}),
      attachments: this.files()
        .filter((f) => !!f.id)
        .map((f) => f.id),
      ...(this.replyTo ? { replyTo: this.replyTo } : {}),
    };
  }

  private isEmpty(draft: Draft): boolean {
    // A signature inserted automatically and left alone is not something the user wrote.
    const text =
      this.editor && this.signatureUnedited() ? this.editor.textWithoutSignature() : draft.text;
    return (
      !draft.to &&
      !draft.cc &&
      !draft.bcc &&
      !draft.subject &&
      !text.trim() &&
      !draft.attachments?.length
    );
  }

  private async persist(draft: Draft): Promise<string> {
    this.saveState.set('saving');
    try {
      const id = await this.store.persistDraft(draft);
      this.saveState.set('saved');
      return id;
    } catch (error) {
      this.saveState.set('idle');
      throw error;
    }
  }

  private reopen(draft: Draft, draftId: string | undefined): void {
    this.shell.openCompose({
      ...this.request(),
      to: draft.to,
      cc: draft.cc,
      bcc: draft.bcc,
      subject: draft.subject,
      text: draft.text,
      html: draft.html ?? '',
      attachments: this.files().filter((f) => !!f.id),
      draftId,
      forwardOf: this.forwardOffered() ? this.request().forwardOf : undefined,
      replyTo: this.replyTo ?? undefined,
    });
  }

  private close(): void {
    this.closed = true;
    this.shell.compose.set(null);
  }

  protected async send(): Promise<void> {
    if (this.sendBlocked()) return;
    this.commitFields();
    const draft = this.draft();
    const invalid = [...this.to(), ...this.cc(), ...this.bcc()].find((r) => !r.valid);
    if (invalid) {
      this.error.set(this.i18n.t('mail.compose.invalidRecipient', { address: invalid.email }));
      return;
    }
    if (!draft.to && !draft.cc && !draft.bcc) {
      this.error.set(this.i18n.t('mail.compose.noRecipient'));
      this.toField().focus();
      return;
    }
    if (this.uploading()) {
      this.error.set(this.i18n.t('mail.compose.stillAttaching'));
      return;
    }
    const size =
      this.files().reduce((sum, f) => sum + f.size, 0) + inlineImageBytes(draft.html ?? '');
    if (size > this.limit()) {
      this.error.set(
        this.i18n.t('mail.compose.tooLargeTotal', {
          limit: formatSize(this.limit(), this.i18n.locale()),
        }),
      );
      return;
    }
    const draftId = await this.autosaver.stop();
    const final = { ...draft, draftId };
    const undo = this.store.send(final);
    this.close();
    const email = this.account()?.email ?? '';
    this.toasts.show(this.i18n.t('mail.toast.sentFrom', { email }), () => {
      undo();
      this.reopen(final, draftId);
    });
  }

  /**
   * Closes, keeping a draft (unless nothing was written). When the draft cannot be saved the
   * composer stays open with an error: nothing written is lost.
   */
  protected async saveAndClose(): Promise<void> {
    this.commitFields();
    const draft = this.draft();
    if (this.isEmpty(draft) && !this.autosaver.id) {
      this.close();
      await this.autosaver.stop();
      return;
    }
    this.autosaver.schedule(draft);
    const result = await this.autosaver.flush();
    if (!result.saved) {
      this.error.set(this.i18n.t('mail.compose.saveFailed'));
      return;
    }
    this.close();
    await this.autosaver.stop();
    this.toasts.show(this.i18n.t('mail.toast.savedToDrafts'));
  }

  protected async discard(): Promise<void> {
    this.commitFields();
    const draft = this.draft();
    this.close();
    const draftId = await this.autosaver.stop();
    const undo = draftId ? this.store.discardDraft(draftId) : () => undefined;
    this.toasts.show(this.i18n.t('mail.toast.draftDiscarded'), () => {
      undo();
      this.reopen(draft, draftId);
    });
  }

  /** Destroyed without closing (another view replaced the mail view): keep the draft. */
  private onDestroy(): void {
    const editor = this.editor;
    if (!this.closed) {
      this.closed = true;
      const request = this.request();
      const draft = this.draft();
      this.autosaver.schedule(draft);
      // Best effort: a failed save was reported by the store, and the request keeps the
      // content so the composer reopens with it.
      void this.autosaver.flush().then(({ id: draftId }) => {
        void this.autosaver.stop();
        if (this.shell.compose() === request) {
          this.shell.compose.set({
            ...request,
            draftId,
            html: draft.html ?? '',
            attachments: this.files().filter((f) => !!f.id),
          });
        }
      });
    }
    editor?.destroy();
    this.editor = null;
  }

  // ---- attachments -------------------------------------------------------------------------

  protected pickFiles(): void {
    this.fileInput().nativeElement.click();
  }

  protected onFilesPicked(event: Event): void {
    const input = event.target as HTMLInputElement;
    const files = Array.from(input.files ?? []);
    input.value = '';
    void this.attach(files);
  }

  /** Adds files within the account's limit; risky or oversized ones are refused with a toast. */
  async attach(files: readonly File[]): Promise<void> {
    if (!files.length) return;
    const used =
      this.files().reduce((sum, f) => sum + f.size, 0) +
      inlineImageBytes(this.editor?.html() ?? '');
    const plan = planAttach(files, used, this.files().length, this.limit());
    const limit = formatSize(this.limit(), this.i18n.locale());
    for (const { file, reason } of plan.refused) {
      this.toasts.show(
        this.i18n.t(
          reason === 'tooMany' ? 'mail.toast.attachTooMany' : 'mail.toast.attachTooLarge',
          { file: file.name, limit },
        ),
      );
    }
    const accountId = this.accountId();
    await Promise.all(
      plan.accepted.map(async (file) => {
        const placeholder: ListedFile = {
          key: ++this.fileKey,
          id: '',
          name: file.name,
          size: file.size,
          contentType: file.type,
        };
        this.files.update((list) => [...list, placeholder]);
        try {
          const staged = await this.store.stageAttachment(accountId, file);
          this.files.update((list) =>
            list.map((f) => (f.key === placeholder.key ? { ...staged, key: f.key } : f)),
          );
          this.changed();
        } catch (error) {
          this.files.update((list) => list.filter((f) => f.key !== placeholder.key));
          const code = (error as { code?: string } | null)?.code;
          this.toasts.show(
            code === 'tabMailAttachmentBlocked'
              ? this.i18n.t('mail.toast.attachBlocked', { file: file.name })
              : code === 'tabMailTooLarge'
                ? this.i18n.t('mail.toast.attachTooLarge', { file: file.name, limit })
                : this.i18n.t('mail.toast.attachFailed', {
                    file: file.name,
                    error: this.i18n.error(error),
                  }),
          );
        }
      }),
    );
  }

  protected removeFile(file: ListedFile): void {
    this.files.update((list) => list.filter((f) => f.key !== file.key));
    this.changed();
  }

  protected async includeOriginal(): Promise<void> {
    const forward = this.request().forwardOf;
    if (!forward) return;
    this.forwardOffered.set(false);
    try {
      const staged = await this.store.stageForwardAttachments(forward.messageId, this.accountId());
      this.files.update((list) => [...list, ...staged.map((a) => this.listed(a))]);
      this.changed();
    } catch (error) {
      this.forwardOffered.set(true);
      this.toasts.show(
        this.i18n.t('mail.toast.attachFailed', { file: '', error: this.i18n.error(error) }),
      );
    }
  }

  protected size(bytes: number): string {
    return formatSize(bytes, this.i18n.locale());
  }

  private static hasFiles(event: DragEvent): boolean {
    return Array.from(event.dataTransfer?.types ?? []).includes('Files');
  }

  protected onDragEnter(event: DragEvent): void {
    if (!Compose.hasFiles(event)) return;
    event.preventDefault();
    this.dragDepth++;
    this.dragging.set(true);
  }

  protected onDragOver(event: DragEvent): void {
    if (!Compose.hasFiles(event)) return;
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = 'copy';
  }

  protected onDragLeave(event: DragEvent): void {
    if (!Compose.hasFiles(event)) return;
    this.dragDepth = Math.max(0, this.dragDepth - 1);
    if (this.dragDepth === 0) this.dragging.set(false);
  }

  protected onDrop(event: DragEvent): void {
    this.dragDepth = 0;
    this.dragging.set(false);
    const files = Array.from(event.dataTransfer?.files ?? []);
    if (!files.length) return;
    event.preventDefault();
    void this.attach(files);
  }

  // ---- keyboard ----------------------------------------------------------------------------

  protected onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      if (this.colorOpen()) this.colorOpen.set(false);
      else if (this.signatureOpen()) this.signatureOpen.set(false);
      else if (this.linkOpen()) this.linkOpen.set(false);
      else if (this.confirmClose()) this.confirmClose.set(false);
      else {
        this.commitFields();
        if (this.isEmpty(this.draft()) && !this.autosaver.id) void this.saveAndClose();
        else this.confirmClose.set(true);
      }
    } else if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      void this.send();
    }
  }

  protected toggleMaximized(): void {
    this.maximized.update((v) => !v);
  }
}

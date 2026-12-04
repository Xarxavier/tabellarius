import {
  ChangeDetectionStrategy,
  Component,
  computed,
  DestroyRef,
  ElementRef,
  inject,
  OnInit,
  signal,
  viewChild,
} from '@angular/core';
import { Icon, ToastService } from '@tab/ui';

import { I18n, TPipe } from '../../i18n';
import type { ComposerEditor, FormatCommand } from '../compose/editor';
import { textToDoc } from '../compose/editor-doc';
import { MailStore } from '../mail-store';
import { Account } from '../models';
import { defaultsOf, Signature, SignatureDefaults, signaturesOf } from './signatures';

/** The signature being written: a new one (`id` empty) or an existing one. */
interface Editing {
  readonly id: string;
  readonly accountId: string;
}

/** An account with its signatures and defaults, as the section lists them. */
interface AccountRow {
  readonly account: Account;
  readonly signatures: readonly Signature[];
  readonly defaults: SignatureDefaults;
}

/** Image types the signature editor embeds (the same as the composer). */
const IMAGE_TYPES = 'image/png,image/jpeg,image/gif,image/webp';

/**
 * Settings › Mail › Signatures: several named signatures per account, written with the
 * composer's editor (formatting, links, embedded images; pasted HTML sanitized), and per account
 * a default for new messages and one for replies and forwards.
 */
@Component({
  selector: 'tab-signature-settings',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, TPipe],
  templateUrl: './signature-settings.html',
  styleUrl: './signature-settings.css',
})
export class SignatureSettings implements OnInit {
  protected readonly store = inject(MailStore);
  private readonly i18n = inject(I18n);
  private readonly toasts = inject(ToastService);

  protected readonly rows = computed<AccountRow[]>(() => {
    const set = this.store.signatures();
    return this.store.accounts().map((account) => ({
      account,
      signatures: signaturesOf(set, account.id),
      defaults: defaultsOf(set, account.id),
    }));
  });
  protected readonly editing = signal<Editing | null>(null);
  protected readonly name = signal('');
  protected readonly error = signal<string | null>(null);
  protected readonly saving = signal(false);
  /** Signature whose delete button was clicked once ("Delete?"). */
  protected readonly confirmDelete = signal<string | null>(null);
  protected readonly imageTypes = IMAGE_TYPES;
  protected readonly linkOpen = signal(false);
  protected readonly linkText = signal('');

  private readonly editorHost = viewChild<ElementRef<HTMLElement>>('sigEditor');
  private readonly nameInput = viewChild<ElementRef<HTMLInputElement>>('sigName');
  private readonly imageInput = viewChild<ElementRef<HTMLInputElement>>('sigImage');
  private readonly linkInput = viewChild<ElementRef<HTMLInputElement>>('sigLink');
  private editor: ComposerEditor | null = null;

  constructor() {
    inject(DestroyRef).onDestroy(() => this.closeEditor());
  }

  ngOnInit(): void {
    void this.store
      .loadSignatures()
      .catch((error) =>
        this.toasts.show(
          this.i18n.t('settings.signatures.loadFailed', { error: this.i18n.error(error) }),
        ),
      );
  }

  protected value(event: Event): string {
    return (event.target as HTMLInputElement).value;
  }

  // ---- editing -----------------------------------------------------------------------------

  protected startNew(accountId: string): void {
    this.open({ id: '', accountId }, '', '');
  }

  protected edit(signature: Signature): void {
    this.open({ id: signature.id, accountId: signature.accountId }, signature.name, signature.html);
  }

  private open(editing: Editing, name: string, html: string): void {
    this.closeEditor();
    this.error.set(null);
    this.name.set(name);
    this.editing.set(editing);
    // The editor goes into the panel once it is rendered.
    setTimeout(() => void this.mountEditor(html));
  }

  private async mountEditor(html: string): Promise<void> {
    const host = this.editorHost()?.nativeElement;
    if (!host || this.editor) return;
    const { createComposerEditor } = await import('../compose/editor');
    if (!this.editing() || this.editor) return;
    this.editor = createComposerEditor({
      element: host,
      content: html || textToDoc(''),
      placeholder: this.i18n.t('settings.signatures.placeholder'),
      label: this.i18n.t('settings.signatures.text'),
      onChange: () => this.error.set(null),
      onState: () => undefined,
      onLinkRequest: () => this.addLink(),
      // A signature has no attachments: only images are embedded.
      onFiles: () => this.error.set(this.i18n.t('settings.signatures.onlyImages')),
      onImageTooLarge: () => this.error.set(this.i18n.t('settings.signatures.imageTooLarge')),
      onRemoteImagesRemoved: (n) =>
        this.error.set(this.i18n.t('mail.compose.remoteImagesRemoved', { n })),
    });
    this.nameInput()?.nativeElement.focus();
  }

  protected run(command: FormatCommand): void {
    this.editor?.run(command);
  }

  protected addLink(): void {
    this.linkText.set('');
    this.linkOpen.set(true);
    setTimeout(() => this.linkInput()?.nativeElement.focus());
  }

  protected onLinkKeydown(event: KeyboardEvent): void {
    if (event.key === 'Enter') {
      event.preventDefault();
      const href = this.linkText().trim();
      if (href && !this.editor?.setLink(href, href)) {
        this.error.set(this.i18n.t('mail.compose.linkInvalid'));
        return;
      }
      this.linkOpen.set(false);
    } else if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      this.linkOpen.set(false);
      this.editor?.focus('end');
    }
  }

  protected pickImage(): void {
    this.imageInput()?.nativeElement.click();
  }

  protected async onImagePicked(event: Event): Promise<void> {
    const input = event.target as HTMLInputElement;
    const files = Array.from(input.files ?? []);
    input.value = '';
    await this.editor?.insertImages(files);
  }

  protected async save(): Promise<void> {
    const editing = this.editing();
    if (!editing || !this.editor || this.saving()) return;
    const name = this.name().trim();
    if (!name) {
      this.error.set(this.i18n.t('settings.signatures.nameRequired'));
      this.nameInput()?.nativeElement.focus();
      return;
    }
    this.saving.set(true);
    try {
      await this.store.saveSignature({
        ...(editing.id ? { id: editing.id } : {}),
        accountId: editing.accountId,
        name,
        html: this.editor.html(),
      });
      this.closeEditor();
      this.toasts.show(this.i18n.t('settings.signatures.saved', { name }));
    } catch (error) {
      this.error.set(
        this.i18n.t('settings.signatures.saveFailed', { error: this.i18n.error(error) }),
      );
    } finally {
      this.saving.set(false);
    }
  }

  protected cancel(): void {
    this.closeEditor();
  }

  protected onPanelKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      this.closeEditor();
    } else if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      void this.save();
    }
  }

  private closeEditor(): void {
    this.editor?.destroy();
    this.editor = null;
    this.editing.set(null);
    this.linkOpen.set(false);
  }

  // ---- list and defaults -------------------------------------------------------------------

  protected async remove(signature: Signature): Promise<void> {
    if (this.confirmDelete() !== signature.id) {
      this.confirmDelete.set(signature.id);
      return;
    }
    this.confirmDelete.set(null);
    try {
      await this.store.deleteSignature(signature.id);
      this.toasts.show(this.i18n.t('settings.signatures.deleted', { name: signature.name }));
    } catch (error) {
      this.toasts.show(
        this.i18n.t('settings.signatures.saveFailed', { error: this.i18n.error(error) }),
      );
    }
  }

  protected cancelDelete(id: string): void {
    if (this.confirmDelete() === id) this.confirmDelete.set(null);
  }

  protected async setDefault(row: AccountRow, use: 'new' | 'reply', event: Event): Promise<void> {
    const id = (event.target as HTMLSelectElement).value || null;
    const defaults: SignatureDefaults = {
      ...row.defaults,
      ...(use === 'new' ? { newId: id } : { replyId: id }),
    };
    try {
      await this.store.setSignatureDefaults(defaults);
    } catch (error) {
      this.toasts.show(
        this.i18n.t('settings.signatures.saveFailed', { error: this.i18n.error(error) }),
      );
    }
  }
}

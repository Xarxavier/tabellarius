import { Injectable, signal } from '@angular/core';

import type { ReplyRef, StagedAttachment } from '../mail/mail-store';
import type { MessageBody } from '../mail/models';

export type AppModule = 'mail' | 'calendar';

export type SecurityLevel = 'relaxed' | 'balanced' | 'strict';

/** What the compose window opens with. */
export interface ComposeRequest {
  readonly title: string;
  readonly accountId?: string;
  readonly to?: string;
  readonly cc?: string;
  readonly bcc?: string;
  readonly subject?: string;
  /** Plain text to start from (used when there is no `html`, `quote` or saved draft content). */
  readonly text?: string;
  /** Editor HTML to start from (reopening after Undo); wins over everything else. */
  readonly html?: string;
  /** Files already staged (reopening after Undo). */
  readonly attachments?: readonly StagedAttachment[];
  /** A saved draft: its Bcc, HTML and files are read from the store when no `html` is given. */
  readonly draftId?: string;
  /** Reply or forward: header lines and the original's sanitized body, quoted under the cursor. */
  readonly quote?: { readonly header: readonly string[]; readonly body: MessageBody };
  /** Reply or forward: the original, so the message is sent in its thread. */
  readonly replyTo?: ReplyRef;
  /** Forward: the original, whose attachments can be included. */
  readonly forwardOf?: { readonly messageId: string; readonly attachments: number };
  /** Replying to a sender flagged by security: show the warning strip. */
  readonly flagged?: boolean;
}

/** Which panels and dialogs are open. */
@Injectable({ providedIn: 'root' })
export class ShellState {
  /** Mail or Calendar, switched from the toolbar. */
  readonly module = signal<AppModule>('mail');
  readonly assistantOpen = signal(false);
  readonly settingsOpen = signal(false);
  readonly paletteOpen = signal(false);
  /** The add-account flow replaces the mail view (first run, or "Add account" in Settings). */
  readonly addingAccount = signal(false);
  readonly compose = signal<ComposeRequest | null>(null);
  readonly securityLevel = signal<SecurityLevel>('balanced');

  /** Opens the composer in the mail view's reading pane (switching to mail if needed). */
  openCompose(request: ComposeRequest = { title: 'New message' }): void {
    this.module.set('mail');
    this.settingsOpen.set(false);
    this.compose.set(request);
  }
}

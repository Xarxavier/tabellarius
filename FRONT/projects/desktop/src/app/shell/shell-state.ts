import { Injectable, signal } from '@angular/core';

export type AppModule = 'mail' | 'calendar';

export type SecurityLevel = 'relaxed' | 'balanced' | 'strict';

/** What the compose window opens with. */
export interface ComposeRequest {
  readonly title: string;
  readonly accountId?: string;
  readonly to?: string;
  readonly cc?: string;
  readonly subject?: string;
  readonly text?: string;
  readonly draftId?: string;
  /** Replying to a sender flagged by security: show the warning strip. */
  readonly flagged?: boolean;
}

const FOLDER_PANE_KEY = 'tabellarius.folderPane';

/** Reads a stored flag; storage may be unavailable (private mode, tests). */
function storedFlag(key: string, fallback: boolean): boolean {
  try {
    const value = localStorage.getItem(key);
    return value === null ? fallback : value === '1';
  } catch {
    return fallback;
  }
}

/** Which panels and dialogs are open. */
@Injectable({ providedIn: 'root' })
export class ShellState {
  /** Mail or Calendar, switched from the dock. */
  readonly module = signal<AppModule>('mail');
  readonly assistantOpen = signal(false);
  readonly settingsOpen = signal(false);
  readonly paletteOpen = signal(false);
  /** The add-account flow replaces the mail view (first run, or "Add account" in Settings). */
  readonly addingAccount = signal(false);
  readonly compose = signal<ComposeRequest | null>(null);
  readonly securityLevel = signal<SecurityLevel>('balanced');
  /** The folder pane next to the message list (remembered on this PC). */
  readonly folderPaneOpen = signal(storedFlag(FOLDER_PANE_KEY, true));

  toggleFolderPane(): void {
    const open = !this.folderPaneOpen();
    this.folderPaneOpen.set(open);
    try {
      localStorage.setItem(FOLDER_PANE_KEY, open ? '1' : '0');
    } catch {
      // Not remembered; the pane still toggles.
    }
  }

  openCompose(request: ComposeRequest = { title: 'New message' }): void {
    this.compose.set(request);
  }
}

import { Draft } from '../mail-store';

/** Saves a draft and resolves with its id in the store. */
export type SaveDraft = (draft: Draft) => Promise<string>;

/** Default quiet time after the last change before the draft is saved. */
export const AUTOSAVE_DELAY_MS = 2500;

/**
 * Autosaves the composer's draft: a change schedules a save after a quiet time; saves never
 * overlap (a change during a save is saved right after it), and the id the first save gets is
 * used by every later save, so one composer keeps exactly one draft.
 */
export class DraftAutosaver {
  private timer: ReturnType<typeof setTimeout> | null = null;
  private pending: (() => Draft) | null = null;
  private lastSaved = '';
  private running: Promise<void> = Promise.resolve();
  private stopped = false;

  constructor(
    private readonly save: SaveDraft,
    private draftId: string | undefined,
    private readonly delayMs = AUTOSAVE_DELAY_MS,
  ) {}

  /** The draft's id once saved (or the id it was opened with). */
  get id(): string | undefined {
    return this.draftId;
  }

  /** Marks this content as already saved (opening an existing draft). */
  markSaved(draft: Draft): void {
    this.lastSaved = this.key(draft);
  }

  /**
   * A change: saves after the quiet time unless another change comes first. A function is read
   * only when the save happens (serializing the editor on every keystroke is avoided).
   */
  schedule(draft: Draft | (() => Draft)): void {
    if (this.stopped) return;
    this.pending = typeof draft === 'function' ? draft : () => draft;
    if (this.timer) clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.flush();
    }, this.delayMs);
  }

  /** Saves any pending change now; resolves with the draft id once every save has finished. */
  flush(): Promise<string | undefined> {
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    const read = this.pending;
    this.pending = null;
    if (read) {
      this.running = this.running.then(() => this.write(read()));
    }
    return this.running.then(() => this.draftId);
  }

  /** No more saves (the draft was sent or discarded); waits for one already running. */
  stop(): Promise<string | undefined> {
    this.stopped = true;
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    this.pending = null;
    return this.running.then(() => this.draftId);
  }

  private key(draft: Draft): string {
    const { draftId: _id, ...content } = draft;
    return JSON.stringify(content);
  }

  private async write(draft: Draft): Promise<void> {
    const key = this.key(draft);
    if (key === this.lastSaved) return;
    try {
      this.draftId = await this.save({ ...draft, draftId: this.draftId });
      this.lastSaved = key;
    } catch {
      // The store already told the user; the next change tries again.
    }
  }
}

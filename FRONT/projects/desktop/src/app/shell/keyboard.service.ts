import { DestroyRef, inject, Injectable } from '@angular/core';
import { DOCUMENT } from '@angular/common';

export interface Shortcut {
  /** `KeyboardEvent.key`, compared case-insensitively. */
  readonly key: string;
  /** Ctrl on Windows/Linux; Cmd also matches, for macOS. */
  readonly ctrl?: boolean;
  readonly shift?: boolean;
  readonly alt?: boolean;
}

export type KeyLike = Pick<KeyboardEvent, 'key' | 'ctrlKey' | 'metaKey' | 'shiftKey' | 'altKey'>;

export function matchesShortcut(event: KeyLike, shortcut: Shortcut): boolean {
  return (
    event.key.toLowerCase() === shortcut.key.toLowerCase() &&
    (event.ctrlKey || event.metaKey) === !!shortcut.ctrl &&
    event.shiftKey === !!shortcut.shift &&
    event.altKey === !!shortcut.alt
  );
}

/** "Ctrl+K" style label (also usable for aria-keyshortcuts with `Control`). */
export function shortcutLabel(shortcut: Shortcut, ctrlName = 'Ctrl'): string {
  return [
    shortcut.ctrl ? ctrlName : null,
    shortcut.alt ? 'Alt' : null,
    shortcut.shift ? 'Shift' : null,
    shortcut.key.length === 1 ? shortcut.key.toUpperCase() : shortcut.key,
  ]
    .filter(Boolean)
    .join('+');
}

interface Binding {
  readonly shortcut: Shortcut;
  readonly handler: (event: KeyboardEvent) => void;
  /** Also fire while typing in a text field. */
  readonly inInputs: boolean;
}

function isTextField(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null;
  return (
    !!el &&
    (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable)
  );
}

/** App-wide keyboard shortcuts. Later registrations win when two match. */
@Injectable({ providedIn: 'root' })
export class KeyboardService {
  private readonly bindings: Binding[] = [];

  constructor() {
    const doc = inject(DOCUMENT);
    const listener = (event: KeyboardEvent) => this.dispatch(event);
    doc.addEventListener('keydown', listener);
    inject(DestroyRef).onDestroy(() => doc.removeEventListener('keydown', listener));
  }

  /** Returns a function that removes the binding. */
  register(
    shortcut: Shortcut,
    handler: (event: KeyboardEvent) => void,
    options: { inInputs?: boolean } = {},
  ): () => void {
    const binding: Binding = { shortcut, handler, inInputs: options.inInputs ?? false };
    this.bindings.push(binding);
    return () => {
      const i = this.bindings.indexOf(binding);
      if (i >= 0) this.bindings.splice(i, 1);
    };
  }

  /**
   * Runs the most recent matching binding. Returns whether one ran. A key a focused component
   * already handled (`defaultPrevented`, e.g. Ctrl+K for a link in the composer) is left alone.
   */
  dispatch(event: KeyboardEvent): boolean {
    if (event.defaultPrevented) return false;
    for (let i = this.bindings.length - 1; i >= 0; i--) {
      const binding = this.bindings[i]!;
      if (!matchesShortcut(event, binding.shortcut)) continue;
      if (!binding.inInputs && isTextField(event.target)) continue;
      event.preventDefault();
      binding.handler(event);
      return true;
    }
    return false;
  }
}

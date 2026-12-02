import { InjectionToken } from '@angular/core';

/** Fixed chrome text of the shared components (command palette, toasts). */
export interface UiText {
  readonly palette: string;
  readonly paletteSearchLabel: string;
  readonly palettePlaceholder: string;
  readonly paletteResults: string;
  readonly paletteNoResults: (query: string) => string;
  readonly paletteMove: string;
  readonly paletteRun: string;
  readonly paletteClose: string;
  readonly undo: string;
  readonly dismiss: string;
}

export const ENGLISH_UI_TEXT: UiText = {
  palette: 'Command palette',
  paletteSearchLabel: 'Search actions, folders and messages',
  palettePlaceholder: 'Type a command, folder or message…',
  paletteResults: 'Results',
  paletteNoResults: (query) => `No results for “${query}”`,
  paletteMove: 'move',
  paletteRun: 'run',
  paletteClose: 'close',
  undo: 'Undo',
  dismiss: 'Dismiss',
};

/**
 * The text for the shared components, read on every render: an app with a language switch
 * provides a function that reads its language signal, so the components follow it.
 */
export const UI_TEXT = new InjectionToken<() => UiText>('UI_TEXT', {
  providedIn: 'root',
  factory: () => () => ENGLISH_UI_TEXT,
});

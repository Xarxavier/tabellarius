import { inject, Provider } from '@angular/core';
import { UI_TEXT, UiText } from '@tab/ui';

import { I18n } from './i18n';

/** Feeds the shared components' chrome text (palette, toasts) from the active language. */
export function provideUiText(): Provider {
  return {
    provide: UI_TEXT,
    useFactory: () => {
      const i18n = inject(I18n);
      return (): UiText => ({
        palette: i18n.t('ui.palette'),
        paletteSearchLabel: i18n.t('ui.paletteSearchLabel'),
        palettePlaceholder: i18n.t('ui.palettePlaceholder'),
        paletteResults: i18n.t('ui.paletteResults'),
        paletteNoResults: (q) => i18n.t('ui.paletteNoResults', { q }),
        paletteMove: i18n.t('ui.paletteMove'),
        paletteRun: i18n.t('ui.paletteRun'),
        paletteClose: i18n.t('ui.paletteClose'),
        undo: i18n.t('ui.undo'),
        dismiss: i18n.t('ui.dismiss'),
      });
    },
  };
}

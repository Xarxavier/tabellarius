import { ChangeDetectionStrategy, Component, computed, inject, input } from '@angular/core';

import { I18n } from '../i18n';
import { confusableLabel, markConfusables } from './security';

/** Text with look-alike characters (Cyrillic, Greek) highlighted and explained. */
@Component({
  selector: 'tab-confusable-text',
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `@for (s of segments(); track $index) {@if (s.mark) {<span class="homoglyph" [title]="s.mark">{{ s.text }}</span>} @else {{{ s.text }}}}`,
})
export class ConfusableText {
  private readonly i18n = inject(I18n);
  readonly text = input.required<string>();
  protected readonly segments = computed(() => markConfusables(this.text(), confusableLabel(this.i18n)));
}

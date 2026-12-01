import { ChangeDetectionStrategy, Component, computed, input } from '@angular/core';

import { markConfusables } from './security';

/** Text with look-alike characters (Cyrillic, Greek) highlighted and explained. */
@Component({
  selector: 'tab-confusable-text',
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `@for (s of segments(); track $index) {@if (s.mark) {<span class="homoglyph" [title]="s.mark">{{ s.text }}</span>} @else {{{ s.text }}}}`,
})
export class ConfusableText {
  readonly text = input.required<string>();
  protected readonly segments = computed(() => markConfusables(this.text()));
}

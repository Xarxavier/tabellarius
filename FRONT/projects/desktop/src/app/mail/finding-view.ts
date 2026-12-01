import { ChangeDetectionStrategy, Component, computed, input } from '@angular/core';
import { Icon, IconName } from '@tab/ui';

import { ConfusableText } from './confusable-text';
import { codePointLabel, Finding, FINDING_TITLES } from './security';

const ICONS: Record<Finding['kind'], IconName> = {
  lookalikeDomain: 'at',
  linkMismatch: 'link',
  hiddenText: 'eyeOff',
  riskyAttachment: 'fileWarn',
};

/** One finding of the security scan, explained in plain words from its typed evidence. */
@Component({
  selector: 'tab-finding',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [ConfusableText, Icon],
  host: { '[class.risk]': 'finding().severity === "critical"', '[attr.data-kind]': 'finding().kind' },
  template: `
    <span class="f-n" aria-hidden="true">{{ number() }}</span>
    <tab-icon [name]="icon()" />
    <div>
      <strong>{{ title() }}</strong>
      @let f = finding();
      <p>
        @switch (f.kind) {
          @case ('lookalikeDomain') {
            <code><tab-confusable-text [text]="f.domain" /></code>
            uses {{ substitutionText() }}. It is not {{ f.imitates }}.
          }
          @case ('linkMismatch') {
            Shows <code>{{ f.shownUrl }}</code> — really opens
            <code class="real">{{ f.actualUrl }}</code>
          }
          @case ('hiddenText') {
            {{ hiddenText() }}
          }
          @case ('riskyAttachment') {
            <code>{{ disguisedName() }}<span class="ext">.{{ f.actualExtension }}</span></code>
            is a {{ f.actualType }} disguised as a {{ f.disguisedAs }}. Download is disabled.
          }
        }
      </p>
    </div>
  `,
  styles: `
    :host {
      display: grid;
      grid-template-columns: auto auto 1fr;
      gap: 0 10px;
      align-items: start;
      padding: 13px 14px;
      border-radius: 13px;
      background: rgba(8, 10, 18, 0.82);
      border: 1px solid rgba(255, 191, 94, 0.18);
      color: var(--hud-warn);
    }
    :host(.risk) {
      border-color: rgba(255, 143, 128, 0.35);
      color: var(--hud-risk);
    }
    .f-n {
      font-family: var(--hud-font-mono);
      font-size: 11px;
      opacity: 0.8;
      margin-top: 3px;
    }
    :host(:not(.risk)) .f-n {
      color: var(--hud-warn-text);
    }
    /* tab-icon renders display: contents, so the box rule targets its svg. */
    :host ::ng-deep .ico {
      margin-top: 1px;
    }
    strong {
      display: block;
      font-family: var(--hud-font-ui);
      font-weight: 600;
      font-size: 13.5px;
      color: var(--hud-text);
    }
    p {
      font-size: 13.5px;
      line-height: 1.5;
      color: var(--hud-text-2);
      margin-top: 2px;
    }
    code {
      font-family: var(--hud-font-mono);
      font-size: 12.5px;
      color: var(--hud-text);
      overflow-wrap: anywhere;
    }
    .real {
      color: var(--hud-warn-text);
    }
    .ext {
      color: var(--hud-risk);
    }
  `,
})
export class FindingView {
  readonly finding = input.required<Finding>();
  readonly index = input(0);

  protected readonly number = computed(() => String(this.index() + 1).padStart(2, '0'));
  protected readonly icon = computed(() => ICONS[this.finding().kind]);
  protected readonly title = computed(() => FINDING_TITLES[this.finding().kind]);

  protected readonly substitutionText = computed(() => {
    const f = this.finding();
    if (f.kind !== 'lookalikeDomain') return '';
    return f.substitutions
      .map((s) => `a ${s.script} “${s.found}” (${codePointLabel(s.found)}) in place of a Latin “${s.imitates}”`)
      .join(' and ');
  });

  protected readonly hiddenText = computed(() => {
    const f = this.finding();
    if (f.kind !== 'hiddenText') return '';
    const words = `${f.wordCount} ${f.wordCount === 1 ? 'word' : 'words'}`;
    const how: Record<typeof f.technique, string> = {
      zeroFontSize: `${words} set to a 0 px font`,
      whiteOnWhite: `${words} of white-on-white text`,
      zeroWidthCharacters: `${words} split with zero-width characters`,
      offscreen: `${words} positioned off-screen`,
    };
    const invisible = f.invisibleCharacters
      ? `, plus ${f.invisibleCharacters} zero-width ${f.invisibleCharacters === 1 ? 'character' : 'characters'} — typically used to slip past spam filters`
      : '';
    return `${how[f.technique]}${invisible}.`;
  });

  protected readonly disguisedName = computed(() => {
    const f = this.finding();
    if (f.kind !== 'riskyAttachment') return '';
    const suffix = `.${f.actualExtension}`;
    return f.fileName.toLowerCase().endsWith(suffix.toLowerCase())
      ? f.fileName.slice(0, -suffix.length)
      : f.fileName;
  });
}

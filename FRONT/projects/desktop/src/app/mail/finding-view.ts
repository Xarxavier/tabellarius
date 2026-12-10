import { ChangeDetectionStrategy, Component, computed, inject, input } from '@angular/core';
import { Icon, IconName } from '@tab/ui';

import { I18n, MessagePart } from '../i18n';
import { ConfusableText } from './confusable-text';
import {
  AUTH_METHOD_NAMES,
  CharacterSubstitution,
  codePointLabel,
  FILE_TYPES,
  Finding,
  FINDING_TITLES,
  HIDDEN_TEXT,
  SCRIPT_NAMES,
  UNCHECKED_TEXT,
  UNICODE_LABELS,
} from './security';

const ICONS: Record<Finding['kind'], IconName> = {
  lookalikeDomain: 'at',
  linkMismatch: 'link',
  hiddenText: 'eyeOff',
  riskyAttachment: 'fileWarn',
  invisibleUnicode: 'eyeOff',
  alternativeMismatch: 'eyeOff',
  senderMismatch: 'at',
  unchecked: 'warning',
  trustedSenderAuthFailed: 'spam',
};

/** One finding of the security scan, explained in plain words from its typed evidence. */
@Component({
  selector: 'tab-finding',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [ConfusableText, Icon],
  host: {
    '[class.risk]': 'finding().severity === "critical"',
    '[class.info]': 'finding().severity === "info"',
    '[attr.data-kind]': 'finding().kind',
  },
  template: `
    <span class="f-n" aria-hidden="true">{{ number() }}</span>
    <tab-icon [name]="icon()" />
    <div>
      <strong>{{ title() }}</strong>
      @let f = finding();
      <p>
        @for (part of parts(); track $index) {
          @switch (part.slot) {
            @case (undefined) {{{ part.text }}}
            @case ('domain') {
              @if (f.kind === 'lookalikeDomain') {<code><tab-confusable-text [text]="f.domain" /></code>}
            }
            @case ('file') {
              @if (f.kind === 'riskyAttachment') {<code>{{ disguisedName() }}<span class="ext">.{{ f.actualExtension }}</span></code>}
            }
            @case ('words') {
              @if (f.kind === 'alternativeMismatch') {<code>{{ f.missingWords.join(' ') }}</code>}
            }
            @case ('shown') {
              @if (f.kind === 'linkMismatch') {<code>{{ f.shownUrl }}</code>}
              @if (f.kind === 'senderMismatch') {<code><tab-confusable-text [text]="f.shown" /></code>}
            }
            @case ('actual') {
              @if (f.kind === 'linkMismatch') {<code class="real">{{ f.actualUrl }}</code>}
              @if (f.kind === 'senderMismatch') {<code class="real"><tab-confusable-text [text]="f.actual" /></code>}
            }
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
      padding: 9px 10px;
      border-radius: 9px;
      background: rgba(0, 0, 0, 0.22);
      border: 1px solid rgba(255, 191, 94, 0.14);
      color: var(--hud-warn);
    }
    :host(.risk) {
      border-color: rgba(255, 143, 128, 0.35);
      color: var(--hud-risk);
    }
    /* Informational (a trusted sender): calm, not a warning. */
    :host(.info) {
      border-color: var(--hud-line);
      color: var(--hud-text-2);
    }
    .f-n {
      font-family: var(--hud-font-mono);
      font-size: 10.5px;
      opacity: 0.9;
      margin-top: 2px;
    }
    :host(:not(.risk):not(.info)) .f-n {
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
      font-size: 12.5px;
      color: #f3e6d3;
    }
    p {
      font-size: 12px;
      line-height: 1.5;
      color: #c9bfae;
      margin-top: 2px;
    }
    code {
      font-family: var(--hud-font-mono);
      font-size: 11px;
      color: var(--hud-text);
      background: rgba(255, 255, 255, 0.05);
      padding: 0 4px;
      border-radius: 4px;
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
  private readonly i18n = inject(I18n);
  readonly finding = input.required<Finding>();
  readonly index = input(0);

  protected readonly number = computed(() => String(this.index() + 1).padStart(2, '0'));
  protected readonly icon = computed(() => ICONS[this.finding().kind]);
  protected readonly title = computed(() => this.i18n.t(FINDING_TITLES[this.finding().kind]));

  /**
   * The explanation as text parts; slots (`domain`, `file`, `shown`, `actual`, `words`) are the
   * evidence, rendered as code in the word order of the active language.
   */
  protected readonly parts = computed<MessagePart[]>(() => {
    const f = this.finding();
    const i18n = this.i18n;
    switch (f.kind) {
      case 'lookalikeDomain':
        return i18n.parts('mail.finding.lookalikeDomain', {
          substitutions: this.substitutionText(f.substitutions),
          imitates: f.imitates,
        });
      case 'linkMismatch':
        return i18n.parts('mail.finding.linkMismatch');
      case 'hiddenText': {
        const words = i18n.t('mail.finding.hidden.words', { n: f.wordCount });
        const invisible = f.invisibleCharacters
          ? i18n.t('mail.finding.hidden.plusInvisible', { n: f.invisibleCharacters })
          : '';
        return [{ text: `${i18n.t(HIDDEN_TEXT[f.technique], { words })}${invisible}.` }];
      }
      case 'riskyAttachment': {
        const known = FILE_TYPES[f.actualType];
        const type = known ? i18n.t(known) : i18n.t('mail.fileType.other', { type: f.actualType });
        return f.disguisedAs
          ? i18n.parts('mail.finding.riskyAttachment', { type, disguise: f.disguisedAs })
          : i18n.parts('mail.finding.riskyAttachment.plain', { type });
      }
      case 'invisibleUnicode':
        return i18n.parts('mail.finding.invisibleUnicode', {
          characters: i18n.t(UNICODE_LABELS[f.category], { n: f.count }),
        });
      case 'alternativeMismatch':
        return i18n.parts('mail.finding.alternativeMismatch');
      case 'senderMismatch':
        return i18n.parts(f.reason === 'displayNameSpoof' ? 'mail.finding.displayNameSpoof' : 'mail.finding.replyToMismatch');
      case 'unchecked':
        return [{ text: i18n.t(UNCHECKED_TEXT[f.reason]) }];
      case 'trustedSenderAuthFailed': {
        const methods = new Intl.ListFormat(i18n.locale(), { type: 'conjunction' }).format(
          f.failed.map((m) => AUTH_METHOD_NAMES[m] ?? m),
        );
        return [{ text: i18n.t('mail.finding.trustedSenderAuthFailed', { methods }) }];
      }
    }
  });

  private substitutionText(substitutions: readonly CharacterSubstitution[]): string {
    const i18n = this.i18n;
    const items = substitutions.map((s) => {
      const script = SCRIPT_NAMES[s.script];
      return i18n.t('mail.finding.substitution', {
        script: script ? i18n.t(script) : s.script,
        found: s.found,
        code: codePointLabel(s.found),
        imitates: s.imitates,
      });
    });
    return new Intl.ListFormat(i18n.locale(), { type: 'conjunction' }).format(items);
  }

  protected readonly disguisedName = computed(() => {
    const f = this.finding();
    if (f.kind !== 'riskyAttachment') return '';
    const suffix = `.${f.actualExtension}`;
    return f.fileName.toLowerCase().endsWith(suffix.toLowerCase())
      ? f.fileName.slice(0, -suffix.length)
      : f.fileName;
  });
}

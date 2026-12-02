import { ChangeDetectionStrategy, Component, input } from '@angular/core';
import { Badge } from '@tab/ui';

import { TPipe } from '../i18n';
import { MessageBody } from './models';

/**
 * Renders a sanitized body. Text interpolation only: whatever a message contains is shown as
 * characters, never parsed as HTML. Links arrive disarmed and are shown struck through.
 */
@Component({
  selector: 'tab-mail-body',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Badge, TPipe],
  template: `
    @for (paragraph of body(); track $index) {
      <p>
        @for (inline of paragraph.inlines; track $index) {
          @switch (inline.kind) {
            @case ('text') {{{ inline.text }}}
            @case ('lineBreak') {<br />}
            @case ('blockedLink') {
              <span class="blocked-link">{{ inline.text }}</span> <tab-badge tone="warn">{{ 'mail.badge.linkBlocked' | t }}</tab-badge>
            }
          }
        }
      </p>
    }
  `,
  styles: `
    :host {
      max-width: 700px;
      font-size: 15.5px;
      line-height: 1.72;
      color: var(--hud-text-body);
      display: flex;
      flex-direction: column;
      gap: 14px;
      overflow-wrap: anywhere;
    }
    .blocked-link {
      color: var(--hud-text-2);
      text-decoration: line-through;
      text-decoration-color: var(--hud-warn);
    }
  `,
})
export class MailBody {
  readonly body = input.required<MessageBody>();
}

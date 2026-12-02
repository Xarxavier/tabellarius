import { Component, computed, inject, input, OnInit, signal } from '@angular/core';
import { RouterLink } from '@angular/router';

import { OPERATOR_PLACEHOLDER, PolicyLang, privacyPolicy } from '../../content/privacy';
import { isPlainEmail, NO_OPERATOR_DETAILS, OperatorDetails, OperatorService } from '../../core/operator.service';

/** `/privacy` (English) and `/es/privacy` (Spanish), chosen by the route's `lang` data. */
@Component({
  selector: 'tab-privacy',
  imports: [RouterLink],
  styleUrl: './privacy.css',
  template: `
    <article class="container page" [attr.lang]="text().lang" aria-labelledby="privacy-title">
      <p class="lang-switch">
        <a [routerLink]="text().otherLanguage.path" [attr.hreflang]="text().otherLanguage.lang" [attr.lang]="text().otherLanguage.lang">{{
          text().otherLanguage.label
        }}</a>
      </p>
      <h1 id="privacy-title">{{ text().title }}</h1>
      <p class="muted">{{ text().updated }}</p>

      @for (block of text().intro; track $index) {
        @if ('p' in block) {
          <p>{{ block.p }}</p>
        } @else {
          <ul class="summary">
            @for (item of block.list; track $index) {
              <li>{{ item }}</li>
            }
          </ul>
        }
      }

      <section aria-labelledby="privacy-operator">
        <h2 id="privacy-operator">{{ text().operator.heading }}</h2>
        <p>{{ text().operator.intro }}</p>
        <dl class="card operator">
          <dt>{{ text().operator.name }}</dt>
          <dd>{{ operator().name ?? placeholder }}</dd>
          <dt>{{ text().operator.email }}</dt>
          <dd>
            @if (operatorEmail(); as email) {
              <a [href]="'mailto:' + email">{{ email }}</a>
            } @else {
              {{ placeholder }}
            }
          </dd>
          <dt>{{ text().operator.address }}</dt>
          <dd>{{ operator().address ?? placeholder }}</dd>
        </dl>
        <p class="muted">{{ text().operator.note }}</p>
      </section>

      @for (section of text().sections; track section.id) {
        <section [attr.aria-labelledby]="'privacy-' + section.id">
          <h2 [id]="'privacy-' + section.id">{{ section.heading }}</h2>
          @for (block of section.blocks; track $index) {
            @if ('p' in block) {
              <p>{{ block.p }}</p>
            } @else {
              <ul>
                @for (item of block.list; track $index) {
                  <li>{{ item }}</li>
                }
              </ul>
            }
          }
        </section>
      }
    </article>
  `,
})
export class Privacy implements OnInit {
  /** From the route data. */
  readonly lang = input<PolicyLang>('en');
  protected readonly text = computed(() => privacyPolicy[this.lang()] ?? privacyPolicy.en);
  protected readonly placeholder = OPERATOR_PLACEHOLDER;

  private readonly operators = inject(OperatorService);
  protected readonly operator = signal<OperatorDetails>(NO_OPERATOR_DETAILS);
  protected readonly operatorEmail = computed(() => {
    const email = this.operator().email;
    return email && isPlainEmail(email) ? email : null;
  });

  async ngOnInit(): Promise<void> {
    this.operator.set(await this.operators.details());
  }
}

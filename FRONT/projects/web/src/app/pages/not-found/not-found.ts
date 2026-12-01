import { Component } from '@angular/core';
import { RouterLink } from '@angular/router';

@Component({
  selector: 'tab-not-found',
  imports: [RouterLink],
  template: `
    <section class="container" aria-labelledby="not-found-title">
      <h1 id="not-found-title">Page not found</h1>
      <p><a routerLink="/">Back to the home page</a></p>
    </section>
  `,
  styles: `
    section {
      padding-top: var(--tab-space-5);
    }
  `,
})
export class NotFound {}

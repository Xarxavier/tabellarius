import { ChangeDetectionStrategy, Component, computed, input } from '@angular/core';

/** One SVG primitive of an icon. Icons are static data: never built from mail content. */
export type IconShape =
  | { readonly t: 'path'; readonly d: string }
  | { readonly t: 'circle'; readonly cx: number; readonly cy: number; readonly r: number }
  | {
      readonly t: 'rect';
      readonly x: number;
      readonly y: number;
      readonly w: number;
      readonly h: number;
      readonly rx: number;
    };

const p = (d: string): IconShape => ({ t: 'path', d });
const c = (cx: number, cy: number, r: number): IconShape => ({ t: 'circle', cx, cy, r });
const r = (x: number, y: number, w: number, h: number, rx: number): IconShape => ({
  t: 'rect',
  x,
  y,
  w,
  h,
  rx,
});

export const ICONS = {
  inbox: [p('M3 13h5l1.5 3h5L16 13h5'), p('M5 5h14l2 8v6H3v-6z')],
  sent: [p('M21 3 10 14M21 3l-7 18-4-7-7-4z')],
  drafts: [p('M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z'), p('M14 3v5h5')],
  archive: [r(3, 4, 18, 4, 1), p('M5 8v11h14V8M10 12h4')],
  spam: [p('M12 3 4 6v6c0 4.5 3.4 8.3 8 9 4.6-.7 8-4.5 8-9V6l-8-3z'), p('M12 8v5M12 16h.01')],
  trash: [p('M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13')],
  flag: [p('M5 21V4M5 4h11l-2 4 2 4H5')],
  clip: [p('m21 12-8.5 8.5a5 5 0 0 1-7-7L14 5a3.5 3.5 0 0 1 5 5l-8.5 8.5a2 2 0 0 1-3-3L15 8')],
  reply: [p('M9 14 4 9l5-5'), p('M4 9h10a6 6 0 0 1 6 6v4')],
  replyAll: [p('M7 14 2 9l5-5'), p('M12 14 7 9l5-5'), p('M7 9h7a6 6 0 0 1 6 6v4')],
  forward: [p('m15 14 5-5-5-5'), p('M20 9H10a6 6 0 0 0-6 6v4')],
  mail: [r(3, 5, 18, 14, 2), p('m3 7 9 6 9-6')],
  check: [p('m5 12 5 5 9-10')],
  x: [p('M6 6l12 12M18 6 6 18')],
  spark: [p('M12 3c.6 4.6 2.4 6.4 7 7-4.6.6-6.4 2.4-7 7-.6-4.6-2.4-6.4-7-7 4.6-.6 6.4-2.4 7-7z')],
  pen: [p('M12 20h9'), p('M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z')],
  lock: [r(4, 11, 16, 10, 2), p('M8 11V7a4 4 0 0 1 8 0v4')],
  unlock: [r(4, 11, 16, 10, 2), p('M8 11V7a4 4 0 0 1 8 0')],
  chev: [p('m6 9 6 6 6-6')],
  eye: [c(12, 12, 3), p('M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12z')],
  eyeOff: [
    p(
      'M3 3l18 18M10.6 6.1A9.8 9.8 0 0 1 12 6c5 0 9 6 9 6a17 17 0 0 1-2.6 3.2M6.6 6.6C4.3 8.1 3 12 3 12s4 6 9 6c1.6 0 3-.4 4.3-1.1',
    ),
    p('M9.9 9.9a3 3 0 0 0 4.2 4.2'),
  ],
  at: [c(12, 12, 4), p('M16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-4 8')],
  link: [
    p('M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1'),
    p('M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1'),
  ],
  file: [p('M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z'), p('M14 3v5h5')],
  fileWarn: [
    p('M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z'),
    p('M14 3v5h5M12 11v4M12 18h.01'),
  ],
  image: [r(3, 4, 18, 16, 2), c(9, 10, 2), p('m21 16-5-5-9 9')],
  download: [p('M12 4v11M7 10l5 5 5-5M5 20h14')],
  back: [p('M15 6l-6 6 6 6')],
  restore: [p('M3 12a9 9 0 1 0 3-6.7L3 8'), p('M3 3v5h5')],
  plus: [p('M12 5v14M5 12h14')],
  shieldOk: [p('M12 3 4 6v6c0 4.5 3.4 8.3 8 9 4.6-.7 8-4.5 8-9V6l-8-3z'), p('m9 12 2 2 4-4')],
  gear: [
    c(12, 12, 3),
    p('M12 2v3M12 19v3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M2 12h3M19 12h3M4.9 19.1 7 17M17 7l2.1-2.1'),
  ],
  sync: [p('M20 12a8 8 0 0 1-14.3 4.9M4 12A8 8 0 0 1 18.3 7.1'), p('M18 3v4h-4M6 21v-4h4')],
  rows: [p('M4 6h16M4 12h16M4 18h16')],
  sidebar: [r(3, 4.5, 18, 15, 3), p('M9 4.5v15')],
  layers: [p('m12 3 9 5-9 5-9-5 9-5z'), p('m3 13 9 5 9-5')],
  folder: [p('M3 6a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z')],
  search: [c(11, 11, 7), p('m20 20-3.5-3.5')],
  filter: [p('M4 5h16l-6 7v6l-4 2v-8z')],
  minimize: [p('M6 12h12')],
  maximize: [r(6, 6, 12, 12, 2)],
  warning: [p('M12 3 2 20h20L12 3z'), p('M12 10v4M12 17h.01')],
  calendar: [r(3, 5, 18, 16, 2), p('M3 10h18M8 3v4M16 3v4')],
  clock: [c(12, 12, 9), p('M12 7v5l3 2')],
  chevLeft: [p('m15 6-6 6 6 6')],
  chevRight: [p('m9 6 6 6-6 6')],
  repeat: [
    p('M17 2l3 3-3 3'),
    p('M4 11V9a4 4 0 0 1 4-4h12'),
    p('M7 22l-3-3 3-3'),
    p('M20 13v2a4 4 0 0 1-4 4H4'),
  ],
  bell: [p('M6 8a6 6 0 0 1 12 0c0 7 3 8 3 8H3s3-1 3-8'), p('M10 21a2 2 0 0 0 4 0')],
  pin: [p('M12 21s-7-6.2-7-11a7 7 0 0 1 14 0c0 4.8-7 11-7 11z'), c(12, 10, 2.5)],
  users: [
    c(9, 8, 3.5),
    p('M2.5 20a6.5 6.5 0 0 1 13 0'),
    p('M16 4.5a3.5 3.5 0 0 1 0 7M18 14a6 6 0 0 1 3.5 6'),
  ],
  globe: [c(12, 12, 9), p('M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18')],
  chart: [p('M4 20V10M10 20V4M16 20v-7M22 20H2')],
  // Composer toolbar.
  listBullet: [p('M9 6h11M9 12h11M9 18h11'), c(4.5, 6, 1), c(4.5, 12, 1), c(4.5, 18, 1)],
  listOrdered: [
    p('M10 6h10M10 12h10M10 18h10'),
    p('M4 4.5h1.5V9M4 9h3'),
    p('M4 14.5a1.5 1.5 0 0 1 3 .5c0 1-3 2.5-3 4h3'),
  ],
  quote: [p('M5 8h4v5c0 2-1 3-3 4'), p('M14 8h4v5c0 2-1 3-3 4')],
  undo: [p('M9 14 4 9l5-5'), p('M4 9h10.5a5.5 5.5 0 0 1 0 11H11')],
  redo: [p('m15 14 5-5-5-5'), p('M20 9H9.5a5.5 5.5 0 0 0 0 11H13')],
  clearFormat: [p('M4 7V5h12v2M10 5v14M7 19h6'), p('m15 13 6 6M21 13l-6 6')],
} as const satisfies Record<string, readonly IconShape[]>;

export type IconName = keyof typeof ICONS;

/** Decorative SVG icon (always `aria-hidden`; label the control that contains it). */
@Component({
  selector: 'tab-icon',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { style: 'display: contents' },
  template: `
    <svg [attr.class]="'ico ' + size()" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      @for (shape of shapes(); track $index) {
        @switch (shape.t) {
          @case ('path') {
            <svg:path [attr.d]="shape.d" />
          }
          @case ('circle') {
            <svg:circle [attr.cx]="shape.cx" [attr.cy]="shape.cy" [attr.r]="shape.r" />
          }
          @case ('rect') {
            <svg:rect
              [attr.x]="shape.x"
              [attr.y]="shape.y"
              [attr.width]="shape.w"
              [attr.height]="shape.h"
              [attr.rx]="shape.rx"
            />
          }
        }
      }
    </svg>
  `,
})
export class Icon {
  readonly name = input.required<IconName>();
  /** Extra classes: `ico-sm`, `ico-lg`, `flag-on`... */
  readonly size = input<string>('');
  protected readonly shapes = computed<readonly IconShape[]>(() => ICONS[this.name()]);
}

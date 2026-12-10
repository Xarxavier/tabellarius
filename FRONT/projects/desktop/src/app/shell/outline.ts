/** A rectangle in the outline's coordinate space (left, top, right, bottom). */
export interface Box {
  readonly l: number;
  readonly t: number;
  readonly r: number;
  readonly b: number;
}

/** Geometry of the scope outline (px). */
export const OUTLINE = {
  /** Corner radius of the active tab's outer (left) corners. */
  tabRadius: 10,
  /** Radius of the concave joins where the tab meets the panel. */
  concave: 12,
  /**
   * Corner radius of the content panel. Must equal the `--hud-radius-panel` token
   * (FRONT/shared/styles/hud-tokens.css) that rounds `.panel`, or the outline drifts off its corners.
   */
  panelRadius: 14,
  /**
   * Half the outline's 1.5 px stroke (`tab-scope-outline`): the panel's left edge is drawn just
   * inside it. Change both together.
   */
  inset: 0.75,
} as const;

const f = (n: number) => String(Math.round(n * 100) / 100);

/** Rounded rectangle around the panel only (the active tab is out of view). */
export function panelPath(panel: Box): string {
  const pr = OUTLINE.panelRadius;
  const x = panel.l + OUTLINE.inset;
  return [
    `M ${f(x)} ${f(panel.t + pr)}`,
    `A ${pr} ${pr} 0 0 1 ${f(x + pr)} ${f(panel.t)}`,
    `L ${f(panel.r - pr)} ${f(panel.t)}`,
    `A ${pr} ${pr} 0 0 1 ${f(panel.r)} ${f(panel.t + pr)}`,
    `L ${f(panel.r)} ${f(panel.b - pr)}`,
    `A ${pr} ${pr} 0 0 1 ${f(panel.r - pr)} ${f(panel.b)}`,
    `L ${f(x + pr)} ${f(panel.b)}`,
    `A ${pr} ${pr} 0 0 1 ${f(x)} ${f(panel.b - pr)}`,
    'Z',
  ].join(' ');
}

/**
 * One continuous outline around the active sidebar tab and the content panel it opens into:
 * the tab's rounded left corners, concave joins into the panel's left edge, then the panel's
 * rounded corners. The tab's top and bottom are clamped so the joins never cut into the panel's
 * own corners. Returns `panelPath` when the tab is not vertically beside the panel (scrolled
 * out of view, or no room for the joins).
 */
export function outlinePath(tab: Box, panel: Box): string {
  const { panelRadius: pr, concave: c } = OUTLINE;
  const top = Math.max(tab.t, panel.t + pr + c);
  const bot = Math.min(tab.b, panel.b - pr - c);
  if (bot - top < 2) return panelPath(panel);
  const tr = Math.max(0, Math.min(OUTLINE.tabRadius, (bot - top) / 2 - 1));
  const x = panel.l + OUTLINE.inset;
  return [
    `M ${f(tab.l + tr)} ${f(top)}`,
    `L ${f(x - c)} ${f(top)}`,
    `A ${c} ${c} 0 0 0 ${f(x)} ${f(top - c)}`,
    `L ${f(x)} ${f(panel.t + pr)}`,
    `A ${pr} ${pr} 0 0 1 ${f(x + pr)} ${f(panel.t)}`,
    `L ${f(panel.r - pr)} ${f(panel.t)}`,
    `A ${pr} ${pr} 0 0 1 ${f(panel.r)} ${f(panel.t + pr)}`,
    `L ${f(panel.r)} ${f(panel.b - pr)}`,
    `A ${pr} ${pr} 0 0 1 ${f(panel.r - pr)} ${f(panel.b)}`,
    `L ${f(x + pr)} ${f(panel.b)}`,
    `A ${pr} ${pr} 0 0 1 ${f(x)} ${f(panel.b - pr)}`,
    `L ${f(x)} ${f(bot + c)}`,
    `A ${c} ${c} 0 0 0 ${f(x - c)} ${f(bot)}`,
    `L ${f(tab.l + tr)} ${f(bot)}`,
    `A ${tr} ${tr} 0 0 1 ${f(tab.l)} ${f(bot - tr)}`,
    `L ${f(tab.l)} ${f(top + tr)}`,
    `A ${tr} ${tr} 0 0 1 ${f(tab.l + tr)} ${f(top)}`,
    'Z',
  ].join(' ');
}

/** `el`'s rectangle relative to `origin`'s (both from getBoundingClientRect). */
export function relativeBox(el: DOMRect, origin: DOMRect): Box {
  return {
    l: el.left - origin.left,
    t: el.top - origin.top,
    r: el.right - origin.left,
    b: el.bottom - origin.top,
  };
}

/** Whether the tab is visible inside its scrolling sidebar (else only the panel is outlined). */
export function tabVisible(tab: Box, viewport: Box): boolean {
  return tab.b > viewport.t && tab.t < viewport.b;
}

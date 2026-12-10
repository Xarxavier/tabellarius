import { Box, OUTLINE, outlinePath, panelPath, relativeBox, tabVisible } from './outline';

/** Parses an SVG path made of M/L/A/Z commands into its commands and end points. */
function commands(d: string): { c: string; x?: number; y?: number; r?: number; sweep?: number }[] {
  const tokens = d.split(' ');
  const out: { c: string; x?: number; y?: number; r?: number; sweep?: number }[] = [];
  for (let i = 0; i < tokens.length;) {
    const c = tokens[i++]!;
    if (c === 'M' || c === 'L') out.push({ c, x: +tokens[i++]!, y: +tokens[i++]! });
    else if (c === 'A') {
      const r = +tokens[i++]!;
      i += 3; // ry, rotation, large-arc
      const sweep = +tokens[i++]!;
      out.push({ c, r, sweep, x: +tokens[i++]!, y: +tokens[i++]! });
    } else out.push({ c });
  }
  return out;
}

// Sidebar tab at x 10–236, panel from x 236 to 1000, y 0–600.
const panel: Box = { l: 236, t: 0, r: 1000, b: 600 };
const tab: Box = { l: 10, t: 200, r: 236, b: 234 };

describe('scope outline geometry', () => {
  it('uses the approved radii: tab 10, concave 12, panel 14', () => {
    expect([OUTLINE.tabRadius, OUTLINE.concave, OUTLINE.panelRadius]).toEqual([10, 12, 14]);
  });

  it('traces the tab and the panel as one closed shape', () => {
    const cmds = commands(outlinePath(tab, panel));
    expect(cmds[0]).toEqual({ c: 'M', x: tab.l + 10, y: tab.t });
    expect(cmds.at(-1)).toEqual({ c: 'Z' });
    const arcs = cmds.filter((c) => c.c === 'A');
    // 2 concave joins + 4 panel corners + 2 tab corners.
    expect(arcs.map((a) => a.r)).toEqual([12, 14, 14, 14, 14, 12, 10, 10]);
    // Concave joins turn the other way (sweep 0) from the convex corners (sweep 1).
    expect(arcs.map((a) => a.sweep)).toEqual([0, 1, 1, 1, 1, 0, 1, 1]);
    // The first join ends on the panel's left edge (inset by half the stroke).
    expect(arcs[0]).toMatchObject({ x: panel.l + OUTLINE.inset, y: tab.t - 12 });
    // The path returns to its start.
    expect(arcs.at(-1)).toMatchObject({ x: tab.l + 10, y: tab.t });
  });

  it('keeps the joins clear of the panel corners when the tab is at the very top', () => {
    const top: Box = { ...tab, t: 2, b: 36 };
    const first = commands(outlinePath(top, panel))[0]!;
    expect(first.y).toBe(panel.t + 14 + 12);
  });

  it('shrinks the tab radius for a short tab', () => {
    const short: Box = { ...tab, t: 300, b: 310 };
    const arcs = commands(outlinePath(short, panel)).filter((c) => c.c === 'A');
    expect(arcs.at(-1)!.r).toBe(4);
  });

  it('outlines only the panel when the tab is not beside it', () => {
    const below: Box = { ...tab, t: 590, b: 620 };
    expect(outlinePath(below, panel)).toBe(panelPath(panel));
    expect(commands(panelPath(panel)).filter((c) => c.c === 'A')).toHaveLength(4);
  });

  it('measures boxes relative to the outline layer and knows when a tab is scrolled away', () => {
    const origin = { left: 100, top: 50, right: 0, bottom: 0 } as DOMRect;
    const el = { left: 110, top: 60, right: 200, bottom: 90 } as DOMRect;
    expect(relativeBox(el, origin)).toEqual({ l: 10, t: 10, r: 100, b: 40 });
    const viewport: Box = { l: 0, t: 40, r: 236, b: 600 };
    expect(tabVisible({ l: 0, t: 0, r: 236, b: 40 }, viewport)).toBe(false);
    expect(tabVisible({ l: 0, t: 20, r: 236, b: 60 }, viewport)).toBe(true);
    expect(tabVisible({ l: 0, t: 600, r: 236, b: 634 }, viewport)).toBe(false);
  });
});

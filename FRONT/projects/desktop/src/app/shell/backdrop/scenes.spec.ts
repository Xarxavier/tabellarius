import { effectiveVariant, GL_RESOLUTION } from './backdrop';
import { buildConstellation, coverTransform, rng, SCENE_H, SCENE_W } from './scenes';

describe('background variants', () => {
  it('fall back to Minimal without WebGL, only for the WebGL ones', () => {
    expect(effectiveVariant('constellation', true)).toBe('constellation');
    expect(effectiveVariant('horizon', true)).toBe('horizon');
    expect(effectiveVariant('constellation', false)).toBe('minimal');
    expect(effectiveVariant('horizon', false)).toBe('minimal');
    expect(effectiveVariant('minimal', false)).toBe('minimal');
    expect(effectiveVariant('none', false)).toBe('none');
  });

  it('render WebGL at reduced resolution', () => {
    expect(GL_RESOLUTION).toBeGreaterThanOrEqual(0.5);
    expect(GL_RESOLUTION).toBeLessThanOrEqual(0.6);
  });
});

describe('scenes', () => {
  it('draw the same sky for the same seed', () => {
    const a = rng(7);
    const b = rng(7);
    const seq = Array.from({ length: 5 }, () => a());
    expect(Array.from({ length: 5 }, () => b())).toEqual(seq);
    expect(seq.every((x) => x >= 0 && x < 1)).toBe(true);

    const one = buildConstellation();
    const two = buildConstellation();
    expect(one.clusters.length).toBe(11);
    expect(one.dust.length).toBe(700);
    expect(one.clusters.map((c) => c.pts.length)).toEqual(two.clusters.map((c) => c.pts.length));
    expect(one.bridges).toEqual(two.bridges);
    // Every link joins two stars of its cluster.
    for (const c of one.clusters) {
      expect(c.edges.every(([p, q]) => p < q && q < c.pts.length)).toBe(true);
    }
  });

  it('cover the window like background-size: cover', () => {
    const same = coverTransform(SCENE_W, SCENE_H);
    expect(same).toEqual({ scale: 1, dx: 0, dy: 0 });
    const wide = coverTransform(SCENE_W * 2, SCENE_H);
    expect(wide.scale).toBe(2);
    expect(wide.dx).toBe(0);
    expect(wide.dy).toBe(-SCENE_H / 2);
    const tall = coverTransform(SCENE_W, SCENE_H * 3);
    expect(tall.scale).toBe(3);
    expect(tall.dy).toBe(0);
    expect(tall.dx).toBe(-SCENE_W);
  });
});

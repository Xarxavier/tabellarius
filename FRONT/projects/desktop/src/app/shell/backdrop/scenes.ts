/**
 * Canvas 2D parts of the animated background: the Constellation light overlay (clusters of
 * linked stars with signals travelling along the links) and the Minimal backdrop (two soft
 * glows and a dot grid). Scenes live in a fixed virtual space of `SCENE_W` × `SCENE_H` that the
 * caller scales to cover the window. Purely decorative: never fed with mail content.
 */

export const SCENE_W = 1280;
export const SCENE_H = 780;
/** Background colour behind everything (matches the shader's darkest tone). */
export const BACKDROP_COLOR = '#05060a';

/** The pointer as the scenes see it, smoothed: position in scene space and presence (0–1). */
export interface PointerState {
  x: number;
  y: number;
  a: number;
}

/** Deterministic PRNG (mulberry32): the same seed always draws the same sky. */
export function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

interface Star {
  readonly hx: number;
  readonly hy: number;
  readonly r: number;
  readonly hub: boolean;
  readonly ph: number;
  x: number;
  y: number;
  glow: number;
}

interface Cluster {
  readonly hue: number;
  readonly sc: number;
  readonly bx: number;
  readonly by: number;
  readonly pts: Star[];
  readonly edges: readonly (readonly [number, number])[];
  readonly pulses: readonly { readonly off: number; readonly sp: number }[];
  readonly depth: number;
  readonly dir: number;
  boost: number;
}

export interface ConstellationScene {
  readonly clusters: readonly Cluster[];
  readonly bridges: readonly (readonly [number, number, number, number])[];
  readonly dust: readonly {
    readonly x: number;
    readonly y: number;
    readonly r: number;
    readonly a: number;
    readonly z: number;
    readonly ph: number;
  }[];
}

/** Cluster centres (fractions of the scene), sizes and hues. */
const CLUSTERS: readonly (readonly [number, number, number, number])[] = [
  [0.18, 0.22, 1.3, 215],
  [0.4, 0.14, 1.0, 275],
  [0.62, 0.26, 1.5, 330],
  [0.86, 0.16, 1.1, 35],
  [0.1, 0.66, 1.2, 150],
  [0.32, 0.58, 1.6, 195],
  [0.55, 0.72, 0.9, 255],
  [0.74, 0.56, 1.4, 20],
  [0.95, 0.78, 1.2, 300],
  [0.46, 0.4, 0.8, 170],
  [0.24, 0.92, 1.0, 45],
];

const nearest = <T>(items: readonly T[], i: number, d2: (a: T, b: T) => number, k: number) =>
  items
    .map((item, j) => [j, d2(items[i]!, item)] as const)
    .filter(([j]) => j !== i)
    .sort((x, y) => x[1] - y[1])
    .slice(0, k)
    .map(([j]) => j);

export function buildConstellation(seed = 7): ConstellationScene {
  const R = rng(seed);
  const gauss = () => (R() + R() + R() - 1.5) / 1.5;
  const clusters = CLUSTERS.map(([fx, fy, sc, hue], i): Cluster => {
    const n = Math.round(34 + sc * 26);
    const pts: Star[] = [];
    for (let j = 0; j < n; j++) {
      const a = R() * Math.PI * 2;
      const d = Math.abs(gauss()) * 120 * sc + 6;
      const hub = R() < 0.07;
      pts.push({
        hx: Math.cos(a) * d,
        hy: Math.sin(a) * d * 0.78,
        r: hub ? 2.6 + R() * 1.6 : 0.7 + R() * 1.5,
        hub,
        ph: R() * 6.28,
        x: 0,
        y: 0,
        glow: 0,
      });
    }
    const d2 = (p: Star, q: Star) => (p.hx - q.hx) ** 2 + (p.hy - q.hy) ** 2;
    const edges: [number, number][] = [];
    pts.forEach((p, a) =>
      nearest(pts, a, d2, p.hub ? 5 : 3).forEach((b) => {
        if (a < b) edges.push([a, b]);
      }),
    );
    const pulses = Array.from({ length: 5 + Math.round(sc * 4) }, () => ({
      off: R() * 40,
      sp: 0.35 + R() * 0.5,
    }));
    return {
      hue,
      sc,
      bx: fx * SCENE_W,
      by: fy * SCENE_H,
      pts,
      edges,
      pulses,
      depth: 0.5 + sc * 0.5,
      dir: i % 2 ? 1 : -1,
      boost: 0,
    };
  });
  const bridges: [number, number, number, number][] = [];
  const c2 = (c: Cluster, d: Cluster) => (c.bx - d.bx) ** 2 + (c.by - d.by) ** 2;
  clusters.forEach((c, a) =>
    nearest(clusters, a, c2, 2).forEach((b) => {
      if (a >= b) return;
      for (let k = 0; k < 2; k++) {
        bridges.push([
          a,
          b,
          Math.floor(R() * c.pts.length),
          Math.floor(R() * clusters[b]!.pts.length),
        ]);
      }
    }),
  );
  const dust = Array.from({ length: 700 }, () => ({
    x: R() * SCENE_W,
    y: R() * SCENE_H,
    r: R() + 0.2,
    a: R() * 0.45 + 0.05,
    z: R(),
    ph: R() * 6.28,
  }));
  return { clusters, bridges, dust };
}

const TAU = Math.PI * 2;

/** Draws the Constellation overlay at time `t` (s), intensity `k` (0–1) and pointer `s`. */
export function drawConstellation(
  g: CanvasRenderingContext2D,
  sc: ConstellationScene,
  t: number,
  k: number,
  s: PointerState,
): void {
  const px = (s.x - SCENE_W / 2) * s.a;
  const py = (s.y - SCENE_H / 2) * s.a;
  for (const d of sc.dust) {
    const tw = 0.6 + 0.4 * Math.sin(t * 1.1 + d.ph);
    g.fillStyle = `rgba(200,210,255,${d.a * tw * k})`;
    g.beginPath();
    g.arc(d.x - px * d.z * 0.015, d.y - py * d.z * 0.015, d.r, 0, TAU);
    g.fill();
  }
  g.globalCompositeOperation = 'lighter';
  sc.clusters.forEach((cl, i) => {
    const rot = t * 0.03 * cl.dir;
    const co = Math.cos(rot);
    const si = Math.sin(rot);
    const cx = cl.bx + Math.sin(t * 0.15 + i) * 14 - px * cl.depth * 0.03;
    const cy = cl.by + Math.cos(t * 0.12 + i) * 10 - py * cl.depth * 0.03;
    const near =
      s.a > 0.01 ? Math.max(0, 1 - Math.hypot(s.x - cx, s.y - cy) / (260 * cl.sc)) * s.a : 0;
    cl.boost = near;
    for (const p of cl.pts) {
      let x = cx + p.hx * co - p.hy * si + Math.sin(t * 0.8 + p.ph) * 2;
      let y = cy + p.hx * si + p.hy * co + Math.cos(t * 0.7 + p.ph) * 2;
      p.glow = 0;
      if (s.a > 0.01) {
        const dx = s.x - x;
        const dy = s.y - y;
        const d = Math.hypot(dx, dy);
        if (d < 220) {
          const f = 1 - d / 220;
          x += dx * f * 0.22 * s.a;
          y += dy * f * 0.22 * s.a;
          p.glow = f * s.a;
        }
      }
      p.x = x;
      p.y = y;
    }
    const R0 = 230 * cl.sc;
    const gl = g.createRadialGradient(cx, cy, 0, cx, cy, R0);
    gl.addColorStop(0, `hsla(${cl.hue},95%,62%,${(0.38 + near * 0.3) * k})`);
    gl.addColorStop(0.45, `hsla(${cl.hue + 20},90%,55%,${(0.14 + near * 0.12) * k})`);
    gl.addColorStop(1, `hsla(${cl.hue},90%,60%,0)`);
    g.fillStyle = gl;
    g.fillRect(cx - R0, cy - R0, R0 * 2, R0 * 2);
    g.strokeStyle = `hsla(${cl.hue},85%,72%,${(0.42 + near * 0.4) * k})`;
    g.lineWidth = 0.9;
    g.beginPath();
    for (const [a, b] of cl.edges) {
      g.moveTo(cl.pts[a]!.x, cl.pts[a]!.y);
      g.lineTo(cl.pts[b]!.x, cl.pts[b]!.y);
    }
    g.stroke();
    // Signals travelling along the links.
    cl.pulses.forEach((pu, j) => {
      const u = t * pu.sp + pu.off;
      const e = cl.edges[(Math.floor(u) * 7919 + j * 104729) % cl.edges.length]!;
      const f = u % 1;
      const p = cl.pts[e[0]]!;
      const q = cl.pts[e[1]]!;
      const x = p.x + (q.x - p.x) * f;
      const y = p.y + (q.y - p.y) * f;
      const pg = g.createRadialGradient(x, y, 0, x, y, 9);
      pg.addColorStop(0, `hsla(${cl.hue},100%,88%,${0.9 * k})`);
      pg.addColorStop(1, `hsla(${cl.hue},100%,70%,0)`);
      g.fillStyle = pg;
      g.fillRect(x - 9, y - 9, 18, 18);
    });
  });
  g.lineWidth = 0.8;
  g.strokeStyle = `rgba(255,255,255,${0.12 * k})`;
  g.setLineDash([2, 5]);
  g.beginPath();
  for (const [a, b, pa, pb] of sc.bridges) {
    const p = sc.clusters[a]!.pts[pa]!;
    const q = sc.clusters[b]!.pts[pb]!;
    g.moveTo(p.x, p.y);
    g.lineTo(q.x, q.y);
  }
  g.stroke();
  g.setLineDash([]);
  for (const cl of sc.clusters) {
    for (const p of cl.pts) {
      const tw = 0.75 + 0.25 * Math.sin(t * 2 + p.ph);
      const rr = p.r * (1 + p.glow * 0.9);
      if (p.hub) {
        const hg = g.createRadialGradient(p.x, p.y, 0, p.x, p.y, rr * 7);
        hg.addColorStop(0, `hsla(${cl.hue},100%,80%,${(0.55 + cl.boost * 0.4) * k})`);
        hg.addColorStop(1, `hsla(${cl.hue},100%,70%,0)`);
        g.fillStyle = hg;
        g.fillRect(p.x - rr * 7, p.y - rr * 7, rr * 14, rr * 14);
      }
      g.fillStyle = `hsla(${cl.hue},95%,${p.hub ? 90 : 76}%,${(0.65 + p.glow * 0.35) * tw * k})`;
      g.beginPath();
      g.arc(p.x, p.y, rr, 0, TAU);
      g.fill();
      if (s.a > 0.01) {
        const d = Math.hypot(s.x - p.x, s.y - p.y);
        if (d < 170) {
          g.lineWidth = 0.7;
          g.strokeStyle = `hsla(${cl.hue},95%,78%,${(1 - d / 170) * 0.6 * s.a * k})`;
          g.beginPath();
          g.moveTo(s.x, s.y);
          g.lineTo(p.x, p.y);
          g.stroke();
        }
      }
    }
  }
  if (s.a > 0.01) {
    const c = g.createRadialGradient(s.x, s.y, 0, s.x, s.y, 70);
    c.addColorStop(0, `rgba(255,255,255,${0.35 * s.a * k})`);
    c.addColorStop(1, 'rgba(255,255,255,0)');
    g.fillStyle = c;
    g.fillRect(s.x - 70, s.y - 70, 140, 140);
  }
  g.globalCompositeOperation = 'source-over';
}

/** Draws the Minimal backdrop (opaque) at time `t`, intensity `k` and pointer `s`. */
export function drawMinimal(
  g: CanvasRenderingContext2D,
  t: number,
  k: number,
  s: PointerState,
): void {
  g.fillStyle = BACKDROP_COLOR;
  g.fillRect(0, 0, SCENE_W, SCENE_H);
  const glows: readonly (readonly [number, number, number, string])[] = [
    [
      SCENE_W * (0.35 + 0.08 * Math.sin(t * 0.07)),
      SCENE_H * (0.4 + 0.1 * Math.cos(t * 0.05)),
      420,
      '90,120,255',
    ],
    [
      SCENE_W * (0.75 + 0.06 * Math.cos(t * 0.06)),
      SCENE_H * (0.65 + 0.08 * Math.sin(t * 0.04)),
      380,
      '217,119,87',
    ],
  ];
  for (const [x, y, r, rgb] of glows) {
    const gr = g.createRadialGradient(x, y, 0, x, y, r);
    gr.addColorStop(0, `rgba(${rgb},${0.09 * k})`);
    gr.addColorStop(1, `rgba(${rgb},0)`);
    g.fillStyle = gr;
    g.fillRect(0, 0, SCENE_W, SCENE_H);
  }
  const step = 26;
  for (let y = step / 2; y < SCENE_H; y += step) {
    for (let x = step / 2; x < SCENE_W; x += step) {
      let a = 0.07 * k;
      let r = 1;
      if (s.a > 0.01) {
        const d = Math.hypot(s.x - x, s.y - y);
        if (d < 180) {
          const f = (1 - d / 180) * s.a;
          a += f * 0.45 * k;
          r += f * 1.4;
        }
      }
      g.fillStyle = `rgba(210,215,235,${a})`;
      g.fillRect(x - r / 2, y - r / 2, r, r);
    }
  }
  if (s.a > 0.01) {
    const m = g.createRadialGradient(s.x, s.y, 0, s.x, s.y, 220);
    m.addColorStop(0, `rgba(217,119,87,${0.1 * s.a * k})`);
    m.addColorStop(1, 'rgba(217,119,87,0)');
    g.fillStyle = m;
    g.fillRect(s.x - 220, s.y - 220, 440, 440);
  }
}

/**
 * Scale and offset that make the scene cover a `w` × `h` surface (centred, cropped on the long
 * side), like `background-size: cover`.
 */
export function coverTransform(w: number, h: number): { scale: number; dx: number; dy: number } {
  const scale = Math.max(w / SCENE_W, h / SCENE_H);
  return { scale, dx: (w - SCENE_W * scale) / 2, dy: (h - SCENE_H * scale) / 2 };
}

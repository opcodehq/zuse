// Copied from apps/web-solid/src/features/interns by scripts/sync-mascots.mjs. Do not edit.
// Geometry for the Intern mascots, ported from
// crates/protocol/src/presentation/intern_mascots/shape.rs.
// Morphing between outlines sampled at the same angles follows
// github.com/jeremy-prt/bloub (MIT).
export type Point = [x: number, y: number];
export const TAU = Math.PI * 2;
/** Every body outline is a radius at this many angles, so any one can become any other. */
export const SAMPLES = 72;
export const clamp = (v: number, low = 0, high = 1) => Math.min(high, Math.max(low, v));
export const lerp = (a: number, b: number, t: number) => a + (b - a) * t;
export const ANGLES = Array.from({ length: SAMPLES }, (_, i) => (i / SAMPLES) * TAU);

/** How far a polygon's edge is from `from`, a point inside it, at `angle`. */
export function reach(points: Point[], from: Point, angle: number) {
  const [dx, dy] = [Math.cos(angle), Math.sin(angle)];
  let best = 0;
  for (const [i, a] of points.entries()) {
    const b = points[(i + 1) % points.length]!;
    const p: Point = [a[0] - from[0], a[1] - from[1]];
    const [ex, ey] = [b[0] - a[0], b[1] - a[1]];
    const den = dx * ey - dy * ex;
    if (Math.abs(den) < 1e-9) continue;
    const along = (p[0] * ey - p[1] * ex) / den;
    const across = (p[0] * dy - p[1] * dx) / den;
    if (along > best && across >= -1e-6 && across <= 1 + 1e-6) best = along;
  }
  return best;
}
/** The radii of a polygon seen from the origin. */
const cast = (points: Point[]) => ANGLES.map(angle => reach(points, [0, 0], angle));
function polygon(sides: number, radius: number, corner: number, turn: number) {
  const points: Point[] = [];
  for (let i = 0; i < sides; i++) {
    const at = turn + (i / sides) * TAU;
    for (let k = 0; k <= 12; k++) {
      const a = at + (k / 12 - 0.5) * TAU / sides;
      points.push([Math.cos(at) * (radius - corner) + Math.cos(a) * corner, Math.sin(at) * (radius - corner) + Math.sin(a) * corner]);
    }
  }
  return cast(points);
}
/** The shape a band takes around two discs. */
function hull([x1, y1, a]: [number, number, number], [x2, y2, b]: [number, number, number]) {
  const base = Math.atan2(y2 - y1, x2 - x1);
  const spread = Math.acos(clamp((a - b) / Math.hypot(x2 - x1, y2 - y1), -1, 1));
  const points: Point[] = [];
  for (let i = 0; i <= 40; i++) {
    const t = base + spread + (TAU - 2 * spread) * i / 40;
    points.push([x1 + Math.cos(t) * a, y1 + Math.sin(t) * a]);
  }
  for (let i = 0; i <= 40; i++) {
    const t = base - spread + 2 * spread * i / 40;
    points.push([x2 + Math.cos(t) * b, y2 + Math.sin(t) * b]);
  }
  return cast(points);
}
const squircle = (power: number, w: number, h: number) =>
  ANGLES.map(a => (Math.abs(Math.cos(a) / w) ** power + Math.abs(Math.sin(a) / h) ** power) ** (-1 / power));
const union = (discs: [number, number, number][]) => ANGLES.map(a => Math.max(...discs.map(([x, y, r]) => {
  const along = Math.cos(a) * x + Math.sin(a) * y;
  const inside = along * along - (x * x + y * y - r * r);
  return inside < 0 ? 0 : along + Math.sqrt(inside);
})));
export const ball = (radius: number) => ANGLES.map(() => radius);
/** The bar of an exclamation mark. */
export const BAR = hull([0, -0.34, 0.21], [0, 0.3, 0.13]).map(r => r * 1.3);

/** A body: its outline, and how large and how low a face sits on it. */
export type Body = { radii: number[]; face: number; drop: number };
export const BODIES = {
  squircle: { radii: squircle(3.7, 0.95, 0.95), face: 1, drop: 0 },
  ball: { radii: ball(1), face: 0.95, drop: 0 },
  pebble: { radii: ANGLES.map(a => 0.97 * (1 + 0.07 * Math.cos(2 * a + 0.5) + 0.035 * Math.cos(3 * a + 2.1))), face: 0.93, drop: 0 },
  pill: { radii: squircle(3, 1.1, 0.8), face: 0.88, drop: 0 },
  tall: { radii: squircle(3, 0.8, 1.04), face: 0.84, drop: -0.1 },
  egg: { radii: ANGLES.map(a => 0.97 * (1 + 0.09 * Math.sin(a)) * (1 - 0.12 * Math.cos(a) ** 2)), face: 0.88, drop: 0.04 },
  hexagon: { radii: polygon(6, 1.05, 0.3, Math.PI / 6), face: 0.9, drop: 0 },
  cloud: { radii: union([[-0.46, 0.22, 0.55], [0.48, 0.22, 0.52], [0, 0.32, 0.6], [-0.26, -0.28, 0.52], [0.3, -0.24, 0.47]]), face: 0.84, drop: 0.05 },
  drop: { radii: hull([0, 0.24, 0.74], [0.06, -0.96, 0.08]), face: 0.74, drop: 0.25 },
  triangle: { radii: polygon(3, 1.13, 0.42, -Math.PI / 2), face: 0.68, drop: 0.16 },
  play: { radii: polygon(3, 1.13, 0.42, 0), face: 0.7, drop: 0 },
  gem: { radii: polygon(4, 1.1, 0.42, 0), face: 0.76, drop: 0 },
} satisfies Record<string, Body>;
export type BodyId = keyof typeof BODIES;

/** A rounded rectangle. */
export function block(x: number, y: number, w: number, h: number, radius: number): Point[] {
  const r = Math.min(radius, w / 2, h / 2);
  const corners: [number, number, number][] = [[x + w - r, y + r, -0.25], [x + w - r, y + h - r, 0], [x + r, y + h - r, 0.25], [x + r, y + r, 0.5]];
  return corners.flatMap(([cx, cy, turn]) => Array.from({ length: 7 }, (_, i): Point => {
    const a = (turn + i / 24) * TAU;
    return [cx + Math.cos(a) * r, cy + Math.sin(a) * r];
  }));
}
export const disc = (x: number, y: number, rx: number, ry = rx): Point[] =>
  Array.from({ length: 24 }, (_, i) => [x + Math.cos(i / 24 * TAU) * rx, y + Math.sin(i / 24 * TAU) * ry]);
/** A four-pointed sparkle. */
export function star(x: number, y: number, size: number): Point[] {
  const tips: Point[] = [[0, -1], [1, 0], [0, 1], [-1, 0]];
  return tips.flatMap((a, i) => [0, 0.25, 0.5, 0.75].map((t): Point => {
    const b = tips[(i + 1) % 4]!;
    return [x + size * (a[0] * (1 - t) ** 2 + b[0] * t * t), y + size * (a[1] * (1 - t) ** 2 + b[1] * t * t)];
  }));
}
/** A cubic curve as points. */
export const cubic = (a: Point, b: Point, c: Point, d: Point): Point[] => Array.from({ length: 13 }, (_, i) => {
  const t = i / 12, u = 1 - t;
  const at = (k: 0 | 1) => u ** 3 * a[k] + 3 * u * u * t * b[k] + 3 * u * t * t * c[k] + t ** 3 * d[k];
  return [at(0), at(1)];
});
/** The outline of a stroke whose half width runs from `from` to `to`, with round or square ends. */
export function ribbon(points: Point[], from: number, to = from, round = true): Point[] {
  const left: Point[] = [], right: Point[] = [], last = points.length - 1;
  const heading = (i: number) => {
    const [a, b] = [points[Math.max(0, i - 1)]!, points[Math.min(last, i + 1)]!];
    return Math.atan2(b[1] - a[1], b[0] - a[0]);
  };
  const cap = (i: number, start: number, half: number): Point[] => !round ? [] : [1, 2, 3, 4, 5].map(k => {
    const a = start + k / 6 * Math.PI;
    return [points[i]![0] + Math.cos(a) * half, points[i]![1] + Math.sin(a) * half];
  });
  for (const [i, [x, y]] of points.entries()) {
    const a = heading(i), half = lerp(from, to, i / last);
    left.push([x + Math.sin(a) * half, y - Math.cos(a) * half]);
    right.push([x - Math.sin(a) * half, y + Math.cos(a) * half]);
  }
  return [...left, ...cap(last, heading(last) - Math.PI / 2, to), ...right.reverse(), ...cap(0, heading(0) + Math.PI / 2, from)];
}
/** A closed outline grown by `by`. */
export function grow(points: Point[], by: number): Point[] {
  const n = points.length;
  return points.map(([x, y], i) => {
    const [a, b] = [points[(i + n - 1) % n]!, points[(i + 1) % n]!];
    const at = Math.atan2(b[1] - a[1], b[0] - a[0]);
    return [x + Math.sin(at) * by, y - Math.cos(at) * by];
  });
}
/** The part of an outline where `side` is not negative; `side` must be linear. */
export function cut(points: Point[], side: (p: Point) => number): Point[] {
  const out: Point[] = [];
  for (const [i, p] of points.entries()) {
    const q = points[(i + 1) % points.length]!;
    const [a, b] = [side(p), side(q)];
    if (a >= 0) out.push(p);
    if (a * b < 0) out.push([lerp(p[0], q[0], a / (a - b)), lerp(p[1], q[1], a / (a - b))]);
  }
  return out;
}
/** The convex outline around `points`, clockwise on screen. */
export function wrap(points: Point[]): Point[] {
  const sorted = [...points].sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const half = (list: Point[]) => {
    const out: Point[] = [];
    for (const p of list) {
      while (out.length > 1) {
        const [a, b] = [out[out.length - 2]!, out[out.length - 1]!];
        if ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) > 0) break;
        out.pop();
      }
      out.push(p);
    }
    return out.slice(0, -1);
  };
  return [...half(sorted), ...half(sorted.reverse())];
}
/** `points` trimmed to a convex outline, so a wide eye never leaves the body. */
export function trim(points: Point[], edge: Point[]): Point[] {
  let out = points;
  for (const [i, a] of edge.entries()) {
    const b = edge[(i + 1) % edge.length]!;
    const side = (p: Point) => (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
    if (out.some(p => side(p) < 0)) out = cut(out, side);
  }
  return out;
}

const n = (v: number) => Math.round(v * 10) / 10 + 0;
/** SVG path data for an outline: straight between points, or curved through them. */
export function path(points: Point[], smooth = false) {
  const count = points.length;
  let d = `M${n(points[0]![0])} ${n(points[0]![1])}`;
  for (let i = 0; i < (smooth ? count : count - 1); i++) {
    const [b, c] = [points[i]!, points[(i + 1) % count]!];
    if (!smooth) { d += `L${n(c[0])} ${n(c[1])}`; continue; }
    const [a, e] = [points[(i + count - 1) % count]!, points[(i + 2) % count]!];
    d += `C${n(b[0] + (c[0] - a[0]) / 6)} ${n(b[1] + (c[1] - a[1]) / 6)} ${n(c[0] - (e[0] - b[0]) / 6)} ${n(c[1] - (e[1] - b[1]) / 6)} ${n(c[0])} ${n(c[1])}`;
  }
  return `${d}Z`;
}

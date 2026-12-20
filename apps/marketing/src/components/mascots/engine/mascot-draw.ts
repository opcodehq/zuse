// Copied from apps/web-solid/src/features/interns by scripts/sync-mascots.mjs. Do not edit.
// Turns a pose into flat filled outlines, back to front. Ported from
// intern_mascots/draw.rs; mascot-parity.json holds both to the same shapes.
// Placing the face on a sphere follows github.com/jeremy-prt/bloub (MIT).
import type { Dot, Eye, Mouth, Pose } from "./mascot-pose";
import { ANGLES, block, clamp, cubic, cut, disc, grow, lerp, path, reach, ribbon, SAMPLES, star, TAU, trim, wrap, type Point } from "./mascot-shapes";

/** The side of the square a mascot is drawn in, centred on 0; streaks may leave it. */
export const SIDE = 210;
export type Layer = { color: number; alpha: number; smooth: boolean; /** The body or a ball: what the 3D style shades. */ lit: boolean; points: Point[] };
const [INK, WHITE, PINK, BLUSH, GOLD, WATER, SMOKE] = [0x1b1b1d, 0xfafafa, 0xff6f86, 0xff5d7d, 0xffd84d, 0x6cc6ff, 0xb4b4bc];

function blend(a: number, b: number, t: number) {
  const at = (shift: number) => Math.round(lerp(a >> shift & 255, b >> shift & 255, t)) << shift;
  return at(16) | at(8) | at(0);
}
/** A bright colour of this hue, in degrees. */
function bright(hue: number) {
  const at = (n: number, shift: number) => {
    const k = (n + hue / 30) % 12;
    return Math.round(255 * (0.64 - 0.32 * Math.max(-1, Math.min(k - 3, 9 - k, 1)))) << shift;
  };
  return at(0, 16) | at(8, 8) | at(4, 0);
}

type Put = (color: number, points: Point[], alpha?: number) => void;
function drawEye(put: Put, e: Eye) {
  const open = 1 - clamp(e.shut), spread = 1 + 0.1 * clamp(e.shut);
  if (open < 0.16) return put(INK, block(-e.w * spread * 0.42, -6.5, e.w * spread * 0.84, 13, 6.5));
  const lidded = (points: Point[]): Point[] => points.map(([x, y]) => [x * spread, y * open]);
  const top = -e.h / 2 + e.h * e.lid, low = e.h / 2 - e.h * e.low;
  if (e.arch) {
    const [a, b] = [e.w * 0.27, e.h * 0.2];
    put(WHITE, lidded(block(-e.w / 2, -e.h / 2, e.w, e.h, 15)));
    put(INK, lidded(ribbon(cubic([-a, b], [-a, -b * 1.7], [a, -b * 1.7], [a, b]), 6, 6, false)));
  } else {
    const between = (points: Point[]) => {
      let out = points;
      if (e.lid > 0.02) out = cut(out, p => p[1] - top - e.slope * p[0]);
      if (e.low > 0.02) out = cut(out, p => low - p[1]);
      return out;
    };
    const [pw, ph] = [Math.min(e.pw, e.w - 6), Math.min(e.ph, e.h - 6)];
    const [mx, my] = [Math.max(0, (e.w - pw) / 2 - 3), Math.max(0, (e.h - ph) / 2 - 3)];
    const [x, y] = [clamp(e.px, -mx, mx), clamp(e.py + e.h * e.lid * 0.4, -my, my)];
    put(WHITE, lidded(between(block(-e.w / 2, -e.h / 2, e.w, e.h, 15))));
    put(INK, lidded(between(block(x - pw / 2, y - ph / 2, pw, ph, Math.min(pw, ph) * 0.24))));
    if (e.star) {
      put(WHITE, lidded(star(x - pw * 0.08, y - ph * 0.06, pw * 0.34)));
      put(WHITE, lidded(star(x + pw * 0.25, y + ph * 0.27, pw * 0.15)));
    }
    if (e.lid > 0.02) {
      const reach = e.w / 2 + 4;
      put(INK, lidded(ribbon([[-reach, top - e.slope * reach], [reach, top + e.slope * reach]], Math.min(5.5, e.lid * 40))));
    }
  }
  if (e.brow > 0.05) {
    const a = e.browTilt / 360 * TAU, [x, y] = [Math.cos(a) * e.w * 0.34, Math.sin(a) * e.w * 0.34], lift = -e.h / 2 - 10 + e.browY;
    put(INK, ribbon([[-x, lift - y], [x, lift + y]], 5), e.brow);
  }
}
function drawMouth(put: Put, m: Mouth) {
  const a = m.w / 2;
  if (m.grit) {
    const h = Math.max(16, m.open + 8);
    put(INK, block(-a, -h / 2, m.w, h, 7));
    put(WHITE, block(-a + 7, -h / 2 + 6, m.w - 14, h - 12, 2));
    for (const x of [-a / 3, a / 3]) put(INK, block(x - 1.75, -h / 2 + 2, 3.5, h - 4, 0));
    return;
  }
  if (m.tongue) {
    const [x, y] = [a * 0.35, m.curve * 0.55 + 3];
    put(INK, block(x - 12.5, y - 2, 25, 25.5, 12));
    put(PINK, block(x - 7.5, y, 15, 18.5, 7.5));
  }
  const [left, right]: Point[] = [[-a, m.skew], [a, -m.skew]];
  const lip = cubic(left!, [-a / 3, lerp(m.curve * 1.5, m.skew, 1 / 3)], [a / 3, lerp(m.curve * 1.5, -m.skew, 1 / 3)], right!);
  put(INK, ribbon(lip, 5.5));
  if (m.open <= 0.5) return;
  const deep = m.curve + m.open * 1.2;
  put(INK, grow([...lip, ...cubic(right!, [a, deep], [-a, deep], left!).slice(1, -1)], 5.5));
  if (m.teeth && m.open > 12) put(WHITE, block(-a * 0.68, m.curve * 0.5 - 1, a * 1.36, Math.min(12, m.open * 0.28), 3.5));
}

/** Where the face's point at (`lon`, `lat`) degrees lands, the way its surface runs there, and how squarely it faces us. */
function onSphere(p: Pose, lon: number, lat: number) {
  const rad = TAU / 360, [u, v] = [lon * rad, lat * rad];
  const [[sy, cy], [sx, cx], [sr, cr]] = [p.yaw, p.pitch, p.roll].map(d => [Math.sin(d * rad), Math.cos(d * rad)]) as [Point, Point, Point];
  const turned = ([a, b, c]: [number, number, number]) => {
    const [x, y] = [a * cr - b * sr, a * sr + b * cr];
    const [up, deep] = [y * cx - c * sx, y * sx + c * cx];
    return [x * cy + deep * sy, up, deep * cy - x * sy] as const;
  };
  return {
    at: turned([Math.sin(u) * Math.cos(v), Math.sin(v), Math.cos(u) * Math.cos(v)]),
    across: turned([Math.cos(u), 0, -Math.sin(u)]),
    down: turned([-Math.sin(u) * Math.sin(v), Math.cos(v), -Math.cos(u) * Math.sin(v)]),
  };
}

/** `p` in `color`, back to front. */
export function draw(p: Pose, color: number): Layer[] {
  const out: Layer[] = [], body = p.dim > 0 ? blend(color, 0x77777d, p.dim * 0.8) : color, edge = blend(body, INK, 0.55);
  const put = (fill: number, points: Point[], alpha = 1, curved = false) => {
    if (points.length > 2 && alpha > 0.01) out.push({ color: fill, alpha, smooth: curved, lit: curved && fill === body, points });
  };
  const streaks = (front: boolean) => {
    for (const arc of p.arcs) for (let i = 0; i < 6; i++) {
      const at = (k: number): Point => {
        const a = arc.from + arc.sweep * k, [x, y] = [Math.cos(a) * arc.radius * 100, Math.sin(a) * arc.radius * arc.flat * 100];
        return [x * Math.cos(arc.tilt) - y * Math.sin(arc.tilt), x * Math.sin(arc.tilt) + y * Math.cos(arc.tilt)];
      };
      if (Math.sin(arc.from + arc.sweep * (i + 0.5) / 6) >= 0 !== front || arc.width < 0.2) continue;
      // Each piece runs a little into the next, so no seam shows.
      const width = (k: number) => arc.width / 2 * (0.15 + 0.85 * k);
      put(bright((arc.hue + i * 12) % 360), ribbon([0, 1, 2, 3, 4].map(k => at((i + k * 0.27) / 6)), width(i / 6), width((i + 1.08) / 6), i === 5));
    }
  };
  const balls = (front: boolean) => {
    for (const o of p.dots) if (o.z >= 0 === front) drawBall(o);
  };
  const drawBall = (o: Dot) => {
    const [x, y] = [o.x * 100, o.y * 100], r = o.r * 100 * (1 + 0.12 * (o.z > -1 ? o.z : 0));
    if (r < 0.3) return;
    // A darker rim keeps a ball readable in front of a body its own colour.
    if (o.z >= 0) put(edge, disc(x, y, r + 3), 1, true);
    put(body, disc(x, y, r), 1, true);
    if (o.eyes) for (const side of [-1, 1]) {
      put(WHITE, block(x + side * r * 0.36 - r * 0.27, y - r * 0.38, r * 0.54, r * 0.6, r * 0.15));
      put(INK, block(x + side * r * 0.36 - r * 0.15, y - r * 0.2, r * 0.3, r * 0.34, r * 0.08));
    }
  };

  streaks(false);
  balls(false);
  const [ct, st] = [Math.cos(p.turn), Math.sin(p.turn)];
  const outline = p.radii.map((r, i): Point => {
    const [x, y] = [r * Math.cos(ANGLES[i]!), r * Math.sin(ANGLES[i]!)];
    return [((x * ct - y * st) * p.sx + p.cx) * 100, ((x * st + y * ct) * p.sy + p.cy) * 100];
  });
  put(body, outline, 1, true);
  if (p.show > 0.02) {
    const hull = wrap(outline), size = p.face * Math.min(1, p.radii.reduce((a, b) => a + b, 0) / SAMPLES / 0.76);
    const on = (lon: number, lat: number, tilt: number, paint: (put: Put) => void) => {
      const { at, across, down } = onSphere(p, lon, lat), a = tilt / 360 * TAU, shown = clamp((at[2] - 0.03) / 0.2) * p.show;
      if (shown <= 0) return;
      paint((fill, points, alpha = 1) => put(fill, trim(points.map(([px, py]): Point => {
        const [x, y] = [px * Math.cos(a) - py * Math.sin(a), px * Math.sin(a) + py * Math.cos(a)];
        return [
          (at[0] * 100 + across[0] * x + down[0] * y) * size * p.sx + p.cx * 100,
          (at[1] * 100 + across[1] * x + down[1] * y) * size * p.sy + (p.cy + p.drop * p.sy) * 100,
        ];
      }), hull), alpha * shown));
    };
    if (p.blush > 0) for (const side of [-1, 1]) on(side * 38, 20, 0, paint => paint(BLUSH, disc(0, 0, 13, 8), 0.6 * p.blush));
    for (const [i, e] of p.eyes.entries()) on(i ? p.split : -p.split, -11, e.tilt, paint => drawEye(paint, e));
    on(p.mouth.x * 0.6, 33 + p.mouth.y * 0.6, 0, paint => drawMouth(paint, p.mouth));
  }
  streaks(true);
  balls(true);
  for (const { kind, x, y, size, alpha } of p.marks) {
    const [cx, cy, s] = [x * 100, y * 100, size / 10];
    const to = (points: Point[]): Point[] => points.map(([px, py]) => [cx + px * s, cy + py * s]);
    if (kind === "spark") put(GOLD, star(cx, cy, size), alpha);
    else if (kind === "puff") put(SMOKE, disc(cx, cy, 8 * s), alpha);
    else if (kind === "drop") put(WATER, to([[0, -11], ...Array.from({ length: 15 }, (_, i): Point => [Math.cos(-0.4 + i * 0.281) * 8, 4 + Math.sin(-0.4 + i * 0.281) * 8])]), alpha);
    else for (const [a, b] of [[[-6, -7], [6, -7]], [[6, -7], [-6, 7]], [[-6, 7], [6, 7]]] as [Point, Point][]) put(blend(body, WHITE, 0.3), to(ribbon([a, b], 1.9)), alpha);
  }
  return out;
}

const LIGHT = [[0, 0.62], [0.2, 0.28], [0.45, 0], [1, -0.45]] as const;
/** The 3D style's gradient for a lit layer, from its brightest point outward; see `Layer::shaded` in Rust. */
export function light({ points, color }: Layer) {
  const [xs, ys] = [points.map(p => p[0]), points.map(p => p[1])];
  const [l, r, t, b] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
  const middle: Point = [(l + r) / 2, (t + b) / 2], out = reach(points, middle, -2.16) * 0.56;
  return {
    x: middle[0] - out * 0.556, y: middle[1] - out * 0.831, r: (r - l + b - t) * 0.43,
    stops: LIGHT.map(([at, level]) => [at, cssColor(blend(color, level > 0 ? WHITE : 0x12061f, Math.abs(level)))] as const),
  };
}

/** 0xRRGGBB as CSS. */
export const cssColor = (color: number) => `#${color.toString(16).padStart(6, "0")}`;
export const svgPath = (layer: Layer) => path(layer.points, layer.smooth);

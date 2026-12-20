// Copied from apps/web-solid/src/features/interns by scripts/sync-mascots.mjs. Do not edit.
// What a mascot's face and body can hold, its expressions, and how one pose
// becomes another. Ported from intern_mascots/pose.rs.
import { BODIES, clamp, lerp, TAU, type BodyId } from "./mascot-shapes";

/** One eye, in units of a body 200 across. Angles are degrees, the rest 0 to 1. */
export type Eye = {
  w: number; h: number; tilt: number;
  /** The upper lid's drop and slope, and the lower lid's rise. */
  lid: number; slope: number; low: number;
  /** The pupil's size and offset. */
  pw: number; ph: number; px: number; py: number;
  brow: number; browY: number; browTilt: number;
  shut: number;
  /** Drawn as a happy arch, or with a sparkle: on or off. */
  arch: number; star: number;
};
export type Mouth = {
  w: number; curve: number; open: number; skew: number; x: number; y: number;
  /** On or off. */
  teeth: number; grit: number; tongue: number;
};
/** A ball beside the body, in body radii; `z` below 0 is behind it. */
export type Dot = { x: number; y: number; z: number; r: number; eyes: boolean };
/** A streak on a tilted orbit. */
export type Arc = { radius: number; flat: number; tilt: number; from: number; sweep: number; hue: number; width: number };
export type Mark = { kind: "spark" | "drop" | "z" | "puff"; x: number; y: number; size: number; alpha: number };
export type Pose = {
  eyes: [Eye, Eye]; mouth: Mouth;
  /** The head's turn, nod (positive looks up) and tilt, and half the angle between the eyes. */
  yaw: number; pitch: number; roll: number; split: number;
  radii: number[]; turn: number; cx: number; cy: number; sx: number; sy: number;
  face: number; drop: number; show: number; blush: number; dim: number;
  /** How far the eyes are free to follow the pointer and wander. */
  free: number;
  dots: Dot[]; arcs: Arc[]; marks: Mark[];
};

export const smooth = (t: number) => { const x = clamp(t); return x * x * (3 - 2 * x); };
export const part = (t: number, from: number, to: number) => clamp((t - from) / (to - from));
export const easeOut = (t: number) => 1 - (1 - clamp(t)) ** 5;
/** Rises over `a`..`b`, holds, and falls over `c`..`d`. */
export const beat = (t: number, a: number, b: number, c: number, d: number) => smooth(part(t, a, b)) * (1 - smooth(part(t, c, d)));
export const overshoot = (t: number) => { const u = clamp(t) - 1; return 1 + 2.4 * u ** 3 + 1.4 * u ** 2; };

const EYE: Eye = { w: 60, h: 60, tilt: 0, lid: 0, slope: 0, low: 0, pw: 42, ph: 42, px: 0, py: 0, brow: 0, browY: 0, browTilt: 0, shut: 0, arch: 0, star: 0 };
const MOUTH: Mouth = { w: 46, curve: 17, open: 0, skew: 0, x: 0, y: 0, teeth: 0, grit: 0, tongue: 0 };
type Head = { yaw?: number; pitch?: number; roll?: number; split?: number };
type Look = { eyes: [Partial<Eye>, Partial<Eye>]; mouth: Partial<Mouth>; head?: Head };
/** The same eye twice, mirrored. */
const pair = (eye: Partial<Eye>): [Partial<Eye>, Partial<Eye>] =>
  [eye, { ...eye, tilt: -(eye.tilt ?? 0), slope: -(eye.slope ?? 0), browTilt: -(eye.browTilt ?? 0) }];

const LOOKS = {
  neutral: { eyes: [{ w: 56, h: 56 }, { w: 64, h: 64, pw: 48, ph: 48 }], mouth: {}, head: { roll: -2 } },
  wide: { eyes: pair({ w: 74, h: 112, pw: 48, ph: 72 }), mouth: { w: 24, curve: 9, y: 17 }, head: { split: 22.5 } },
  happy: { eyes: pair({ arch: 1, h: 56 }), mouth: { w: 54, curve: 24 } },
  laughing: { eyes: pair({ arch: 1, w: 58, h: 50, tilt: 5 }), mouth: { w: 72, curve: 2, open: 52, teeth: 1 }, head: { pitch: 9 } },
  excited: { eyes: pair({ w: 66, h: 70, pw: 50, ph: 54, star: 1 }), mouth: { w: 62, curve: 4, open: 42, teeth: 1 }, head: { split: 22 } },
  surprised: { eyes: pair({ w: 62, h: 74, pw: 26, ph: 26, brow: 1, browY: -9 }), mouth: { w: 12, curve: -15, open: 30, y: 5 }, head: { split: 22 } },
  angry: { eyes: pair({ w: 62, h: 54, lid: 0.3, slope: 0.5, pw: 26, ph: 28, py: 6 }), mouth: { w: 66, open: 24, grit: 1 }, head: { pitch: -4 } },
  sad: { eyes: pair({ w: 56, lid: 0.24, slope: -0.42, pw: 38, ph: 40, py: 8 }), mouth: { w: 40, curve: -17, y: 5 }, head: { pitch: -7 } },
  scared: { eyes: pair({ w: 64, h: 76, pw: 16, ph: 16, brow: 1, browY: -6, browTilt: -14 }), mouth: { w: 48, open: 12, grit: 1 }, head: { split: 22 } },
  suspicious: { eyes: [{ w: 64, h: 54, lid: 0.44, pw: 26, ph: 30 }, { w: 62, h: 50, lid: 0.3, low: 0.2, slope: 0.12, pw: 24, ph: 28 }], mouth: { w: 34, curve: 0, skew: 5, x: 8 }, head: { roll: -4 } },
  confused: { eyes: [{ w: 66, h: 70, pw: 30, ph: 30, py: -8, brow: 1, browY: -7, browTilt: -8 }, { w: 50, h: 40, lid: 0.25, pw: 22, ph: 24, brow: 1, browTilt: 8 }], mouth: { w: 38, curve: -6, skew: 6, x: 4 } },
  curious: { eyes: [{ h: 62, pw: 40, brow: 1, browY: -3 }, { w: 70, h: 74, pw: 48, ph: 50, brow: 1, browY: -9, browTilt: 8 }], mouth: { w: 24, curve: 9, x: 5 }, head: { roll: 10 } },
  proud: { eyes: pair({ h: 46, lid: 0.42, pw: 40, ph: 36, slope: -0.1 }), mouth: { w: 56, curve: 18, skew: 5 }, head: { pitch: 8 } },
  shy: { eyes: pair({ w: 50, h: 52, pw: 34, ph: 36, px: -9, py: 6 }), mouth: { w: 22, curve: 9 }, head: { yaw: -14, pitch: -9, roll: -8 } },
  unimpressed: { eyes: pair({ w: 66, h: 56, lid: 0.46, pw: 32, ph: 36 }), mouth: { w: 40, curve: 0 } },
  sleepy: { eyes: pair({ h: 48, lid: 0.55, pw: 38, ph: 38, py: 5 }), mouth: { w: 13, curve: -5, open: 10, y: 3 } },
  wink: { eyes: [{ w: 64, h: 66, pw: 46, ph: 48 }, { w: 58, h: 50, shut: 1 }], mouth: { w: 54, curve: 18, skew: 8, x: 5 }, head: { roll: 6 } },
  cheeky: { eyes: [{ w: 62, h: 64, px: 6 }, { w: 56, h: 44, lid: 0.28, pw: 34, ph: 34, px: 6 }], mouth: { w: 56, curve: 15, skew: 3, tongue: 1 }, head: { roll: -7 } },
  dizzy: { eyes: [{ w: 70, h: 72, pw: 26, ph: 26, px: 12 }, { w: 52, h: 54, pw: 18, ph: 18, px: -10, py: 8 }], mouth: { w: 44, curve: -8, skew: 4 } },
} satisfies Record<string, Look>;
export type LookId = keyof typeof LOOKS;

export function pose(body: BodyId, id: LookId): Pose {
  const { eyes, mouth, head }: Look = LOOKS[id];
  const { radii, face, drop } = BODIES[body];
  return {
    eyes: [{ ...EYE, ...eyes[0] }, { ...EYE, ...eyes[1] }], mouth: { ...MOUTH, ...mouth },
    yaw: 0, pitch: 0, roll: 0, split: 21, ...head,
    radii, turn: 0, cx: 0, cy: 0, sx: 1, sy: 1, face, drop, show: 1, blush: id === "shy" ? 1 : 0, dim: 0, free: 0,
    dots: [], arcs: [], marks: [],
  };
}

export const toward = (p: Pose, radii: number[], k: number) => { p.radii = p.radii.map((r, i) => lerp(r, radii[i]!, k)); };
export function become(p: Pose, id: BodyId, k: number) {
  const { radii, face, drop } = BODIES[id];
  toward(p, radii, k);
  p.face = lerp(p.face, face, k);
  p.drop = lerp(p.drop, drop, k);
}
/** Stretch (positive) or squash about the base, keeping the volume. */
export function squash(p: Pose, v: number) {
  p.sy *= 1 + v;
  p.sx *= 1 - v * 0.75;
  p.cy -= v * 0.95;
}
/** One jump, `q` of the way through: crouch, leap tall, land flat, settle. */
export function hop(p: Pose, q: number, height: number) {
  if (q <= 0 || q >= 1) return;
  const [crouch, air, land] = [part(q, 0, 0.2), part(q, 0.2, 0.68), part(q, 0.68, 1)];
  p.cy -= height * 1.5 * Math.sin(air * Math.PI);
  squash(p, height * (0.7 * Math.max(0, Math.sin(air * TAU)) + 0.25 * Math.sin(air * Math.PI)
    - 0.8 * Math.sin(crouch * Math.PI) - 0.9 * Math.sin(land * TAU) * (1 - land)));
}
/** The big eye-open: tall whites, big pupils, lids away, the mouth tucked under. */
export function widen(p: Pose, k: number) {
  if (k <= 0) return;
  for (const e of p.eyes) {
    if (e.arch) continue;
    const up = (from: number, to: number) => lerp(from, Math.max(from, to), k);
    [e.w, e.h, e.pw, e.ph] = [up(e.w, 74), up(e.h, 112), up(e.pw, 48), up(e.ph, 72)];
    e.lid *= 1 - k;
    e.low *= 1 - k;
    e.brow *= 1 - k;
  }
  const m = p.mouth;
  p.split += 1.5 * k;
  m.y += 17 * k;
  m.w = lerp(m.w, Math.min(m.w, 30), k);
  m.open *= 1 - 0.6 * k;
  m.curve *= 1 - 0.4 * k;
}
/** Look toward (`x`, `y`), -1 to 1, with head and eyes together. */
export function gaze(p: Pose, x: number, y: number) {
  p.yaw += x * 15;
  p.pitch -= y * 12;
  for (const e of p.eyes) { e.px += x * 12; e.py += y * 12; }
}

/** Forget what is too small or faint to draw. Blending away from a pose only shrinks and fades these. */
export function prune(p: Pose) {
  // Nearness makes a ball up to 1.12 times bigger.
  p.dots = p.dots.filter(o => o.r * 112 >= 0.3);
  p.arcs = p.arcs.filter(a => a.width >= 0.2);
  p.marks = p.marks.filter(m => m.alpha > 0.01);
}

const numbers = <T extends Record<string, unknown>>(a: T, b: T, t: number): T =>
  Object.fromEntries(Object.entries(b).map(([key, to]) => [key, typeof to === "number" ? lerp(a[key] as number, to, t) : to])) as T;
/** The pose `t` of the way from `a` to `b`. What cannot blend comes from `b` once `swapped`. */
export function mix(a: Pose, b: Pose, t: number, swapped: boolean): Pose {
  const eye = (i: 0 | 1): Eye => {
    const shown = (swapped ? b : a).eyes[i];
    return { ...numbers(a.eyes[i], b.eyes[i], t), arch: shown.arch, star: shown.star };
  };
  const { teeth, grit, tongue } = (swapped ? b : a).mouth;
  // Turns take the short way round; balls leave the body and melt back into it.
  const near = (from: number, to: number, full: number) => to + ((from - to) % full + full * 1.5) % full - full / 2;
  const melt = (dots: Dot[], k: number, c: Pose) => dots.map(o =>
    ({ ...o, x: lerp(c.cx, o.x, k), y: lerp(c.cy, o.y, k), r: o.r * Math.min(1, k * 1.6), z: k < 0.75 ? -1 : o.z }));
  return {
    ...numbers({ ...a, yaw: near(a.yaw, b.yaw, 360), turn: near(a.turn, b.turn, TAU) }, b, t),
    eyes: [eye(0), eye(1)],
    mouth: { ...numbers(a.mouth, b.mouth, t), teeth, grit, tongue },
    radii: a.radii.map((r, i) => lerp(r, b.radii[i]!, t)),
    show: lerp(a.show, b.show, smooth(part(t, 0.25, 0.45))),
    dots: [...melt(a.dots, 1 - t, b), ...melt(b.dots, t, b)],
    arcs: [...a.arcs.map(o => ({ ...o, width: o.width * (1 - t) })), ...b.arcs.map(o => ({ ...o, width: o.width * t }))],
    marks: [...a.marks.map(o => ({ ...o, alpha: o.alpha * (1 - t) })), ...b.marks.map(o => ({ ...o, alpha: o.alpha * t }))],
  };
}

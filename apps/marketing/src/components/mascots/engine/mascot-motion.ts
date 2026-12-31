// Copied from apps/web-solid/src/features/interns by scripts/sync-mascots.mjs. Do not edit.
// How the Intern mascots move, ported from intern_mascots/motion.rs so web and
// desktop move the same way. mascot-parity.json holds both to the same shapes.
import type { Activity } from "./types";
import { become, beat, easeOut, gaze, hop, mix, overshoot, part, pose, prune, smooth, squash, toward, widen, type LookId, type Mark, type Pose } from "./mascot-pose";
import { BAR, ball, clamp, lerp, TAU, type BodyId, type Point } from "./mascot-shapes";

export type Mascot = { id: string; name: string; about: string; body: BodyId; look: LookId };
export type Mood = "awake" | "resting" | "offline" | "working" | "delegating" | "needsYou" | "blocked" | "done";
export const moodLabel: Record<Mood, string> = {
  awake: "Idle", resting: "Resting", offline: "Offline", working: "Working",
  delegating: "Threads working", needsYou: "Needs you", blocked: "Needs attention", done: "Done",
};
export const busy = (mood: Mood) => mood === "working" || mood === "delegating";
/** The mood to show on a surface in the mascot's own color, where only its face can be seen: some moods hide it to make a shape of the body. */
export const onOwnColor = (mood: Mood): Mood => mood === "needsYou" || mood === "done" ? "awake" : mood;

/** Something a mascot can be seen doing. */
export type Act = "idle" | "resting" | "offline" | "thinking" | "replying" | "reading" | "searching" | "editing"
  | "command" | "building" | "delegating" | "waiting" | "needsYou" | "blocked" | "done";
const MOODS: Record<Mood, Act> = {
  awake: "idle", resting: "resting", offline: "offline", working: "editing",
  delegating: "delegating", needsYou: "needsYou", blocked: "blocked", done: "done",
};
const ACTIVITIES: Record<Activity, Act> = {
  thinking: "thinking", stream: "replying", read: "reading", search: "searching", webSearch: "searching", fetch: "searching",
  edit: "editing", write: "editing", command: "command", build: "building", delegate: "delegating", wait: "waiting", other: "editing",
};
export const actOf = (mood: Mood, activity?: Activity): Act => (activity ? ACTIVITIES[activity] : MOODS[mood]);

export const EYES_FOLLOW_MS = 72;
export const HEAD_FOLLOW_MS = 190;
/** How long one act takes to become the next. */
export const MORPH_MS = 720;

export function hash(text: string) {
  let value = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(text)) value = Math.imul(value ^ byte, 0x01000193) >>> 0;
  return value;
}
/** A steady random number in 0..1 for `n`. */
function random(n: number) {
  let h = Math.imul(n ^ 0x9e3779b9, 0x45d9f3b);
  h = Math.imul(h ^ (h >>> 16), 0x45d9f3b);
  return ((h ^ (h >>> 16)) >>> 0) / 2 ** 32;
}
const sin = Math.sin;
const wave = (t: number, period: number) => sin(t / period * TAU);
function mark(p: Pose, kind: Mark["kind"], x: number, y: number, size: number, alpha: number) {
  if (alpha > 0.01 && size > 0.1) p.marks.push({ kind, x, y, size, alpha });
}
const tear = (p: Pose, q: number) => { if (q < 1) mark(p, "drop", -0.5, -0.02 + q * q * 0.8, 11 * Math.min(1, q * 5), 1 - part(q, 0.8, 1)); };
function orbit(a: number, radius: number, flat: number, tilt: number) {
  const [x, y] = [Math.cos(a) * radius, sin(a) * radius * flat];
  return { x: x * Math.cos(tilt) - y * sin(tilt), y: x * sin(tilt) + y * Math.cos(tilt), z: sin(a) };
}

/** What an expression does with the whole body, `t` seconds in. */
function perform(p: Pose, look: LookId, t: number) {
  const [left, right] = p.eyes;
  const eyes = (change: (e: typeof left) => void) => p.eyes.forEach(change);
  switch (look) {
    case "neutral": break;
    case "wide": {
      const g = beat(t, 0.5, 0.65, 1.2, 1.35) - beat(t, 1.25, 1.4, 2, 2.2);
      squash(p, 0.07 * beat(t, 0, 0.18, 0.3, 0.8));
      gaze(p, g * 0.6, 0);
      break;
    }
    case "happy": p.roll += sin(t * 2.6) * 6; squash(p, sin(t * 5.2) * 0.025); break;
    case "laughing": {
      const on = beat(t % 2.6, 0, 0.15, 1.8, 2.2), shake = Math.abs(sin(t * 13));
      p.cy -= shake * 0.07 * on;
      squash(p, (shake - 0.5) * 0.09 * on);
      p.pitch += on * 7;
      p.roll += sin(t * 6.5) * 4 * on;
      p.mouth.open *= 1 - 0.28 * on * (1 - shake);
      break;
    }
    case "excited":
      hop(p, (t % 0.85) / 0.85, 0.16);
      p.roll += wave(t, 1.7) * 7;
      for (let i = 0; i < 4; i++) {
        const q = (t * 0.9 + i / 4) % 1, a = -2.5 + i * 0.63;
        mark(p, "spark", Math.cos(a) * (0.98 + q * 0.16), sin(a) * (0.98 + q * 0.16), 13 * sin(q * Math.PI), 1);
      }
      break;
    case "surprised": hop(p, t / 0.6, 0.16); squash(p, 0.05 * beat(t, 0.5, 0.6, 2, 2.4)); break;
    case "angry": {
      const q = t % 2.4, on = beat(q, 0.2, 0.8, 1.7, 2);
      p.cx += sin(t * 62) * 0.018 * on;
      squash(p, -0.07 * on);
      for (const side of [-1, 1]) for (const i of [0, 1]) {
        const puff = part(q, 0.7 + i * 0.25, 1.5 + i * 0.25);
        if (puff > 0 && puff < 1) mark(p, "puff", side * (0.88 + puff * 0.22), -0.75 - puff * 0.2, 8 + 10 * puff, 0.75 * (1 - puff));
      }
      break;
    }
    case "sad": squash(p, -0.05 + sin(t * 1.7) * 0.018); p.roll += sin(t * 0.9) * 5; tear(p, (t % 2.6) / 1.5); break;
    case "scared": {
      const side = Math.sign(sin(t * 2.2)), q = (t % 1.9) / 1.2;
      p.cx += sin(t * 48) * 0.014;
      squash(p, 0.05);
      eyes(e => { e.px += side * 10; });
      p.yaw += side * 5;
      if (q < 1) mark(p, "drop", 0.8, -0.72 + q * q * 0.6, 12 * Math.min(1, q * 5), 1 - part(q, 0.7, 1));
      break;
    }
    case "suspicious": {
      const q = (t % 4) / 4, g = smooth(part(q, 0.05, 0.14)) - 2 * smooth(part(q, 0.45, 0.6)) + smooth(part(q, 0.93, 1));
      p.yaw += g * 15;
      eyes(e => { e.px += g * 14; });
      break;
    }
    case "confused": { const g = sin(t * 1.5); p.roll += Math.sign(g) * 12 * Math.min(1, Math.abs(g) * 3); break; }
    case "curious": p.yaw += sin(t * 1.4) * 13; p.pitch += 5 * sin(t * 2.1); squash(p, 0.05 * Math.max(0, sin(t * 2.8))); break;
    case "proud": { const puffed = 1.02 + 0.02 * sin(t * 2); p.sx *= puffed; p.sy *= puffed; break; }
    case "shy": {
      const peek = beat(t % 3.2, 1, 1.25, 2, 2.3);
      p.yaw += peek * 22;
      p.pitch += peek * 8;
      eyes(e => { e.px += peek * 14; });
      break;
    }
    case "unimpressed": {
      const g = beat(t % 4, 0.4, 0.7, 1.9, 2.2);
      eyes(e => { e.px += g * 13; e.lid += 0.06 * g; });
      p.yaw += g * 5;
      break;
    }
    case "sleepy": {
      const q = t % 4.2, nod = smooth(q / 2) * (1 - easeOut(part(q, 2.1, 2.35)));
      p.pitch -= nod * 15;
      p.roll += nod * 9;
      eyes(e => { e.lid = lerp(e.lid, 0.95, nod); });
      squash(p, -0.05 * nod + 0.06 * beat(q, 2.1, 2.22, 2.3, 2.7));
      break;
    }
    case "wink": {
      const on = beat(t % 2.4, 0.5, 0.6, 1.5, 1.6);
      right.shut = 1 - beat(t % 2.4, 0.1, 0.2, 0.5, 0.6);
      hop(p, part(t % 2.4, 0.5, 1.05), 0.09);
      if (on > 0.5) mark(p, "spark", 0.86, -0.74, 14 * overshoot(part(t % 2.4, 0.55, 0.8)), 1 - part(t % 2.4, 1.1, 1.5));
      break;
    }
    case "cheeky": p.roll += sin(t * 5) * 5; p.yaw += sin(t * 2.5) * 7; squash(p, sin(t * 10) * 0.02); break;
    case "dizzy":
      p.roll += sin(t * 2.4) * 14;
      p.cx += sin(t * 2.4) * 0.05;
      for (const [e, way] of [[left, 1], [right, -1]] as const) {
        e.px = Math.cos(t * 7 * way) * 12;
        e.py = sin(t * 7 * way) * 12;
      }
      break;
  }
}

/** Seconds between an idle mascot's moments; it holds still for most of them, so a quiet list costs nothing to draw. */
const IDLE = 12;
function idle(body: BodyId, look: LookId, t: number): Pose {
  const q = t % IDLE, acting = beat(q, 5.5, 5.8, 8.1, 8.6);
  let p = pose(body, look);
  if (acting > 0) {
    const performed = pose(body, look);
    perform(performed, look, q - 5.5);
    p = mix(p, performed, acting, true);
  }
  if (look !== "sleepy") widen(p, 0.85 * beat(q, 2, 2.14, 3, 3.3));
  hop(p, part(q, 10, 10.7), 0.08);
  p.free = 1;
  return p;
}

/** Acts that repeat, and how often. The others run on. */
const LOOPS: Partial<Record<Act, number>> = { thinking: 4.6, reading: 3.4, command: 2.6, building: 4, needsYou: 5.6, blocked: 4.4 };

/** The pose `seconds` into `act`. */
export function actPose(mascot: Mascot, act: Act, seconds: number): Pose {
  const { body } = mascot;
  const t = LOOPS[act] ? seconds % LOOPS[act] : seconds;
  switch (act) {
    case "idle": return idle(body, mascot.look, t);
    case "resting": case "offline": {
      const p = pose(body, "sleepy");
      for (const e of p.eyes) { e.shut = 1; e.lid = 0; }
      Object.assign(p.mouth, { w: 30, curve: act === "resting" ? 10 : 0, open: 0, y: 0 });
      p.pitch = -9;
      squash(p, -0.05);
      if (act === "offline") { p.dim = 1; return p; }
      p.roll = 4;
      const q = t % IDLE;
      squash(p, 0.05 * beat(q, 0, 1.3, 1.3, 2.6));
      for (const i of [0, 1]) {
        const z = part(q, i * 0.8, 2.2 + i * 0.8);
        mark(p, "z", 0.55 + z * 0.4, -0.68 - z * 0.42, 9 + z * 9, sin(z * Math.PI));
      }
      return p;
    }
    case "thinking": {
      // A look up, then the body gathers itself into three bouncing dots and back.
      const p = pose(body, "curious"), k = beat(t, 1.45, 1.9, 3.9, 4.35), up = beat(t, 0, 0.3, 1.2, 1.45);
      gaze(p, 0.6 * up * Math.cos(t * 1.5), -0.4 * up);
      widen(p, 0.75 * beat(t, 0.05, 0.2, 0.75, 1.05));
      squash(p, -0.16 * beat(t, 1.15, 1.4, 1.45, 1.7) + 0.1 * beat(t, 4.1, 4.25, 4.3, 4.55));
      toward(p, ball(0.23), k);
      p.show = 1 - part(k, 0, 0.35);
      const bounce = (i: number) => Math.max(0, wave(t - 1.85 - i * 0.17, 0.95)) * k;
      p.cy -= 0.3 * bounce(1);
      for (const i of [0, 2]) if (k > 0.25) p.dots.push({ x: (i - 1) * 0.62 * k, y: -0.3 * bounce(i), z: -1, r: 0.23 * smooth(part(k, 0.25, 0.9)), eyes: false });
      return p;
    }
    case "replying": {
      const p = pose(body, "neutral");
      const say = clamp((0.5 + 0.5 * sin(t * 15)) * (0.65 + 0.5 * sin(t * 4.3))) * beat(t % 3.4, 0, 0.1, 2.8, 2.95);
      Object.assign(p.mouth, { w: 46 - 10 * sin(t * 5.1) * say, curve: lerp(15, 3, say), open: 34 * say, teeth: 1 });
      widen(p, 0.7 * beat(t % 4.4, 2.2, 2.35, 2.9, 3.2));
      gaze(p, 0.35 * sin(t * 1.9), 0.1 * sin(t * 3));
      p.roll += 5 * sin(t * 2.3);
      squash(p, 0.035 * say);
      p.free = 0.5;
      return p;
    }
    case "reading": {
      // Four stops along each line, then back to the start of the next.
      const p = pose(body, "neutral"), q = t % 1.7, step = part(q, 0, 1.35) * 4;
      const x = q < 1.35 ? (Math.floor(step) + smooth(step % 1 * 3)) / 4 : 1 - smooth((q - 1.35) / 0.25);
      gaze(p, x * 1.6 - 0.8, t > 1.45 ? 0.65 : 0.15);
      for (const e of p.eyes) { e.lid = 0.22; e.pw *= 0.72; e.ph *= 0.75; }
      Object.assign(p.mouth, { w: 26, curve: 5 });
      return p;
    }
    case "searching": {
      const p = pose(body, "surprised"), a = t * 4.4;
      p.sx *= 0.7;
      p.sy *= 0.7;
      for (const e of p.eyes) { e.pw = e.ph = 32; e.brow = 0; }
      Object.assign(p.mouth, { w: 20, curve: 6, open: 0, y: 0 });
      gaze(p, Math.cos(a), sin(a) * 0.6);
      for (const i of [0, 1, 2]) p.arcs.push({ radius: 1.06 - i * 0.07, flat: 0.34 - i * 0.03, tilt: -0.42, from: a - 1.9 - i * 0.1, sweep: 1.9, hue: i * 45, width: 10 - i * 2 });
      p.dots.push({ ...orbit(a, 1.06, 0.34, -0.42), r: 0.11, eyes: false });
      return p;
    }
    case "editing": {
      const p = pose(body, "cheeky"), q = (t % 1.6) / 1.6, s = q < 0.82 ? q / 0.82 : 1 - smooth((q - 0.82) / 0.18);
      p.roll = -5 + s * 10;
      Object.assign(p.mouth, { w: 40, curve: 9, skew: 0 });
      gaze(p, s * 1.4 - 0.7, 0.95 + 0.12 * sin(t * 26));
      for (const e of p.eyes) { e.lid = 0.3; e.px -= 6; }
      p.cx += (s - 0.5) * 0.07;
      squash(p, 0.02 * sin(t * 26));
      return p;
    }
    case "command": {
      // It becomes a play button and spins.
      const p = pose(body, "proud"), k = beat(t, 0, 0.4, 2.1, 2.5), s = smooth(part(t, 0.45, 1.9));
      become(p, "play", k);
      p.turn = TAU * s;
      p.pitch = 0;
      p.yaw = 60 * sin(s * TAU);
      p.sx *= 1 - 0.16 * k;
      p.sy *= 1 - 0.16 * k;
      const on = beat(t, 0.5, 0.8, 1.6, 1.95);
      if (on > 0) for (const i of [0, 1, 2]) p.arcs.push({ radius: 1.1, flat: 0.97, tilt: 0, from: TAU * s + i * TAU / 3 - 0.9, sweep: 1, hue: i * 60, width: 7 * on });
      return p;
    }
    case "building": {
      const shapes: BodyId[] = [body, "hexagon", "triangle", "gem", body], i = Math.min(3, Math.floor(t)), q = t - i;
      const p = pose(shapes[i]!, "neutral"), way = i % 2 ? 1 : -1;
      become(p, shapes[i + 1]!, easeOut(part(q, 0.22, 0.6)));
      hop(p, part(q, 0.02, 0.8), 0.13);
      p.roll += 8 * sin(q * TAU) * way;
      for (const e of p.eyes) e.lid = 0.22;
      gaze(p, 0.4 * way, 0.2);
      return p;
    }
    case "delegating": {
      const p = pose(body, "neutral"), a = t * 1.9;
      p.mouth.curve = 22;
      p.sx *= 0.72;
      p.sy *= 0.72;
      p.cy -= 0.16;
      gaze(p, Math.cos(a) * 0.9, sin(a) * 0.35);
      for (const i of [0, 1, 2]) {
        const at = orbit(a + i * TAU / 3, 0.98, 0.3, -0.1);
        p.dots.push({ ...at, y: at.y + 0.34, r: 0.23, eyes: true });
      }
      return p;
    }
    case "waiting": {
      const p = pose(body, "neutral"), q = (t % 0.72) / 0.72, height = 4 * q * (1 - q);
      toward(p, ball(0.26), 1);
      p.show = 0;
      p.cy += 0.62 - 0.85 * height;
      const flat = q < 0.12 || q > 0.9 ? -0.3 : 0.16 * (1 - height);
      p.sy *= 1 + flat;
      p.sx *= 1 - flat * 0.7;
      return p;
    }
    case "needsYou": {
      // Two beats: a jump with eyes wide, then the body snaps into an exclamation mark.
      const p = pose(body, "surprised"), k = beat(t, 1.5, 1.85, 3.7, 4.05), tap = clamp(t - 1.9, 0, 1.8) * Math.PI / 0.45;
      hop(p, part(t, 0.15, 0.85), 0.18);
      for (const e of p.eyes) e.pw = e.ph = 34;
      Object.assign(p.mouth, { w: 34, curve: 12, open: 10, y: 0 });
      widen(p, beat(t, 0.2, 0.38, 1.1, 1.4));
      squash(p, -0.15 * beat(t, 1.25, 1.45, 1.5, 1.65));
      p.show = 1 - part(k, 0, 0.3);
      toward(p, BAR, k);
      p.cy -= k * (0.18 + 0.1 * Math.abs(sin(tap)));
      p.turn = 0.2 * k * sin(tap);
      if (k > 0.3) p.dots.push({ x: 0, y: lerp(0.2, 0.64, k), z: -1, r: 0.19 * smooth(part(k, 0.3, 1)), eyes: false });
      p.free = 1 - k;
      return p;
    }
    case "blocked": {
      const p = pose(body, "sad"), s = part(t, 0.3, 1.3);
      p.yaw += sin(s * TAU * 2.5) * 26 * (1 - s * 0.5);
      squash(p, -0.07 * beat(t, 1.2, 1.6, 2.7, 3.1));
      if (t > 1.5) tear(p, part(t, 1.5, 2.8));
      p.free = 0.4;
      return p;
    }
    case "done": {
      // It bursts, comes back together spinning, laughs, and is simply happy from then on.
      const after = idle(body, "happy", t);
      if (t >= 4.6) return after;
      const p = pose(body, "laughing"), k = easeOut(part(t, 0.12, 0.5)) * (1 - overshoot(part(t, 0.85, 1.4)));
      toward(p, ball(0.15), Math.max(0, k));
      if (k < 0) { p.sx *= 1 - k * 0.7; p.sy *= 1 - k * 0.7; }
      p.show = t < 0.12 ? 1 : smooth(part(t, 1, 1.2));
      p.yaw += 360 * (1 - easeOut(part(t, 0.95, 2.1)));
      for (let i = 0; i < 12; i++) {
        const a = i * 2.399, q = part(t, 0.18 + i % 3 * 0.04, 1.15 + i % 4 * 0.07), far = easeOut(q) * (0.95 + i % 3 * 0.12);
        const [x, y] = [Math.cos(a) * far, sin(a) * far];
        if (q <= 0 || q >= 1) continue;
        if (i % 3) p.dots.push({ x, y: y + q * q * 0.18, z: -1, r: (0.1 - i % 3 * 0.022) * (1 - q), eyes: false });
        else mark(p, "spark", x, y, 17 * (1 - q), 1);
      }
      if (t > 1.9) perform(p, "laughing", t - 1.9);
      return t < 4.2 ? p : mix(p, after, smooth(part(t, 4.2, 4.6)), t > 4.4);
    }
  }
}

/** A still pose that still says what the Intern is doing, for reduced motion. */
export function stillPose(mascot: Mascot, act: Act): Pose {
  const at: Partial<Record<Act, number>> = { replying: 0.35, reading: 0.5, searching: 0.9, editing: 0.4, command: 0.42, building: 0.8, delegating: 1, waiting: 0.36, needsYou: 2.8, done: IDLE * 4, resting: 5 };
  return actPose(mascot, act, at[act] ?? 0);
}

/** How far the eyes fly open on arriving at an act; the calm ones don't. */
const POP: Partial<Record<Act, number>> = { resting: 0, offline: 0, waiting: 0, done: 0, blocked: 0.35, command: 0.7 };
/** Long enough ago that an act shown for the first time isn't seen starting. */
const SETTLED = 48;

/** One mascot over time: what it is doing, and how it got there from what it did before. */
export class Animator {
  private from: Pose | null = null;
  private since: number;
  constructor(private mascot: Mascot, private act: Act, now: number) {
    // Each mascot is at its own point, so a list doesn't move in step.
    this.since = now - SETTLED - hash(mascot.id) % 1000 / 1000 * IDLE;
  }
  /** Change act from whatever is on screen. The same act again does nothing. */
  set(act: Act, now: number, eyes: Point = [0, 0], head: Point = [0, 0]) {
    if (act === this.act) return;
    this.from = this.pose(now, eyes, head);
    // Else quick changes would pile up every act's balls and marks.
    prune(this.from);
    this.act = act;
    this.since = now;
  }
  /** The pose at `now`, in seconds, looking toward `eyes` and `head`: smoothed pointer targets in -1..1. */
  pose(now: number, eyes: Point = [0, 0], head: Point = [0, 0]): Pose {
    const since = Math.max(0, now - this.since), seed = hash(this.mascot.id);
    let p = actPose(this.mascot, this.act, since);
    const { free } = p, t = now + seed % 1000 / 50;
    // Eyes jump and hold, the way eyes do, and the pointer takes over from that.
    const step = Math.floor(t / 2.1), jump = easeOut(t % 2.1 / 0.13);
    const spot = (n: number): Point => random(n + seed) < 0.45 ? [0, 0] : [(random(n * 3 + seed) - 0.5) * 15, (random(n * 5 + seed) - 0.5) * 10];
    const [last, next] = [spot(step - 1), spot(step)];
    for (const e of p.eyes) {
      e.px += free * (lerp(last[0], next[0], jump) * (1 - Math.abs(eyes[0])) + eyes[0] * 14);
      e.py += free * (lerp(last[1], next[1], jump) * (1 - Math.abs(eyes[1])) + eyes[1] * 13);
    }
    p.yaw += head[0] * 20 * free;
    // Looking down stops short, so the mouth stays on the body.
    p.pitch -= head[1] * (head[1] > 0 ? 7 : 15) * free;
    // A blink every few seconds, now and then twice.
    const turn = Math.floor(t / 3.1), q = t - turn * 3.1 - random(turn + seed) * 1.4 - 0.3;
    const blink = (u: number) => u < 0 || u > 0.2 ? 0 : u < 0.07 ? u / 0.07 : u < 0.1 ? 1 : 1 - (u - 0.1) / 0.1;
    let shut = Math.max(blink(q), random(turn * 9 + seed) < 0.25 ? blink(q - 0.26) : 0);
    if (this.from && since < 1.3) {
      // The eyes shut over the old act, fly open huge on the new one, then settle into it. The body wobbles like jelly.
      const k = since / (MORPH_MS / 1000);
      if (k < 1) p = mix(this.from, p, 1 - (1 - k) ** 3.4, k > 0.15);
      widen(p, (POP[this.act] ?? 1) * beat(since, 0.12, 0.27, 0.55, 1.05));
      squash(p, sin(since * 17) * Math.exp(-since * 5.5) * -0.16);
      shut = since > 0.26 ? 0 : since < 0.08 ? since / 0.08 : since < 0.11 ? 1 : 1 - (since - 0.11) / 0.15;
    }
    for (const e of p.eyes) e.shut = Math.max(e.shut, shut);
    return p;
  }
}

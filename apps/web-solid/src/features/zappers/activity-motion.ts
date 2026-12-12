import type { Activity } from "../transcript/turn-activity";
import type { Mood, Pose } from "./mascot-motion";
import type { Mascot } from "./mascots";

const smooth = (t: number) => {
  const x = Math.min(1, Math.max(0, t));
  return x * x * (3 - 2 * x);
};
const pulse = (t: number, start: number, peak: number, end: number) =>
  smooth((t - start) / (peak - start)) * (1 - smooth((t - peak) / (end - peak)));

const neutral = {
  gaze: 0, y: 0, gap: 11.4, width: 4.4, height: 10.4, tilt: 0, cant: 0, roll: 0,
  lift: 0, squash: 0, core: 1, radar: 0, orbit: 0, eyes: 1, smile: 0, asymmetry: 0,
};
export type Expression = typeof neutral;

export function moodExpression(mascot: Mascot, mood: Mood, pose: Pose): Expression {
  const eye = mascot.eyes[0]!;
  const face = {
    ...neutral,
    width: 4.4 + (eye.w - .18) * 21,
    height: 10.4 + (eye.h - .38) * 20,
    gap: 11.4 + (Math.abs(eye.x) - .21) * 13,
    gaze: pose.yaw * .27 + pose.gaze[0] * 13,
    y: pose.pitch * .26 + pose.gaze[1] * 10 + (eye.y + .06) * 13,
  };
  switch (mood) {
    case "working": return { ...face, width: 6.7, height: 14.5 };
    case "delegating": return { ...face, y: -3, tilt: 9 };
    case "needsYou": return { ...face, height: 8, width: 9, gap: 12.5, roll: -12 };
    case "blocked": return { ...face, y: 6, gap: 10, height: 8, cant: 22 };
    case "offline": case "resting": return { ...face, y: 1, height: 3.8, width: 7.5, cant: -12 };
    case "done": return { ...face, smile: pose.smile };
    default: return face;
  }
}

export function expression(activity: Activity, seconds: number): Expression {
  const wave = (period: number) => Math.sin(seconds * Math.PI * 2 / period);
  const breath = wave(2.8);
  switch (activity) {
    case "thinking": return neutral;
    case "search": case "webSearch":
      return { ...neutral, eyes: 0, core: .56 + breath * .018, radar: 1 };
    case "wait": return { ...neutral, eyes: 0, core: .54 + breath * .022, orbit: 1 };
    case "read": {
      const t = seconds % 1.45;
      const scan = smooth(t / 1.18) - smooth((t - 1.18) / .27);
      const line = smooth((seconds % 2.9 - 1.18) / .27) - smooth((seconds % 2.9 - 2.63) / .27);
      return { ...neutral, gaze: 12 * scan - 6, y: -5.6 + line * 4.3, gap: 10.5,
        height: 6.5, width: 5, roll: 12 - 18 * scan, tilt: 5, cant: -6, asymmetry: .12 - .2 * scan, squash: breath * .016 };
    }
    case "stream":
      return { ...neutral, gaze: 1.6 + wave(1.9) * 1.7, y: -1.5 + wave(.8) * .45, tilt: -4,
        roll: -5 + 3 * wave(2.4), width: 4.3, height: 10 + .55 * wave(.75), squash: wave(1.5) * .014 };
    case "edit": case "write": {
      const scan = smooth((seconds % 1.7) / 1.32) - smooth((seconds % 1.7 - 1.32) / .38);
      return { ...neutral, gaze: -5.5 + scan * 7.5, y: 2.6 + wave(.85) * .45, width: 9.4, height: 8.5,
        gap: 12.7, roll: 9 - scan * 13, tilt: -11, cant: -19, asymmetry: .15 - .06 * scan, squash: .025 * breath };
    }
    case "command":
      return { ...neutral, height: 15 + breath * .5, width: 7.1, gap: 12.2, y: -.8, squash: wave(1.25) * .026 };
    case "build":
      return { ...neutral, gaze: -4.5 + wave(2.4) * 2.5, y: -5.8 + breath, roll: 15 + wave(2.8) * 4, tilt: 4 };
    case "delegate":
      return { ...neutral, gaze: 6.5 * wave(2.6), y: -1, tilt: -6, gap: 10.4, roll: 6 * wave(2.6) };
    case "fetch": return { ...neutral, gaze: -6.1 + breath * 1.2, y: 1, gap: 10, tilt: 3, width: 4.1 };
    case "other": return { ...neutral, height: 14.6, width: 6.7, gap: 12, lift: breath * .7, squash: .022 * breath };
  }
}

export class ActivityMotion {
  private started: number;
  private last: number;
  private work: number;
  private speed = 0;
  private movement: Expression;
  private activity?: Activity;
  private began = 0;

  constructor(activity: Activity, ms: number) {
    this.started = this.last = ms;
    this.work = activity === "thinking" ? 0 : 1;
    this.movement = { ...expression(activity, 0) };
  }

  frame(ms: number, activity: Activity) {
    const target = activity === "thinking" ? 0 : 1;
    if (activity !== this.activity) {
      this.activity = activity;
      this.began = ms;
    }
    let dt = Math.min(0.1, Math.max(0, (ms - this.last) / 1000));
    const seconds = Math.max(0, ms - this.began) / 1000;
    const next = expression(activity, seconds);
    const follow = 1 - Math.exp(-dt * 16);
    for (const key of Object.keys(neutral) as (keyof Expression)[]) {
      this.movement[key] += (next[key] - this.movement[key]) * follow;
    }
    this.last = ms;
    while (dt > 0) {
      const step = Math.min(dt, 1 / 120);
      this.speed += ((target - this.work) * 245 - this.speed * 23) * step;
      this.work += this.speed * step;
      dt -= step;
    }
    const time = (ms - this.started) / 1000;
    const t = time % 3.8;
    const w = activity === "read" ? seconds % 2.9 : activity === "stream" ? seconds % 4.3 : time % 3.75;
    const blend = (a: number, b: number) => a * (1 - this.work) + b * this.work;
    const glance = smooth((t - .2) / .55) - smooth((t - 1.03) / .33);
    const gather = pulse(t, 1.06, 1.26, 1.48);
    const morph = Math.max(0, blend(smooth((t - 1.24) / .32) - smooth((t - 2.58) / .4), 0));
    const rebound = pulse(t, 2.72, 2.99, 3.28);
    const lift = blend(3 * glance - 2 * gather + 4 * rebound, this.movement.lift);
    const squash = blend(.17 * gather - .06 * rebound, this.movement.squash);
    const size = Math.max(.08, this.movement.core - .88 * morph + blend(.08 * rebound, 0));
    const roll = blend(-12 * glance + 6 * rebound, this.movement.roll);
    const blink = blend(pulse(t, 1.14, 1.27, 1.49), activity === "read"
      ? pulse(w, 2.62, 2.74, 2.89) : pulse(w, 2.21, 2.32, 2.47));
    return {
      ...this.movement, lift, roll, size, squash, blink, morph,
      work: Math.min(1, Math.max(0, this.work)),
      gaze: blend(glance * 2.4, this.movement.gaze),
      x: blend(-2 * glance, 0) || 0,
      y: blend(-glance * 3.2, this.movement.y),
      dots: [0, 1, 2].map(i => {
        const wave = pulse(t, 1.44 + i * .16, 1.65 + i * .16, 1.9 + i * .16)
          + pulse(t, 2.05 + i * .14, 2.22 + i * .14, 2.48 + i * .14);
        return { x: (i - 1) * 14 * morph, y: -5 * wave * morph, size: morph * (.78 + .38 * wave) };
      }),
    };
  }
}

import { Animator, EYES_FOLLOW_MS, HEAD_FOLLOW_MS, stillPose, type Mood, type Point } from "./mascot-motion";
import { ActivityMotion, expression, moodExpression } from "./activity-motion";
import type { Activity } from "../transcript/turn-activity";
import type { Mascot } from "./mascots";

export type Face = {
  svg: SVGSVGElement;
  body: SVGGElement;
  eyesGroup: SVGGElement;
  pupils: SVGPathElement[];
  decoration: SVGGElement;
  mascot: Mascot;
  animator: Animator;
  motion?: ActivityMotion;
  activity?: Activity;
  eyes: Point;
  head: Point;
  target: Point;
  visible: boolean;
};

/** How far the pointer must be, in CSS pixels, for a full turn. */
const LOOK_REACH = 360;
const live = new Set<Face>();
const epoch = typeof performance === "undefined" ? 0 : performance.now();
let frame: number | null = null;
let last = 0;
let pointer: Point | null = null;
let pointerMoved = false;
let observer: IntersectionObserver | null = null;
let listening = false;

export const reducedMotion = () => typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
export const clock = () => (typeof performance === "undefined" ? Date.now() : performance.now()) - epoch;
/** Whether the loop is scheduled; for tests. */
export const running = () => frame !== null;
export const liveCount = () => live.size;

const n = (value: number) => Number(value.toFixed(2));
const attr = (node: Element, name: string, value: string | number) => {
  const next = String(value);
  if (node.getAttribute(name) === next) return false;
  node.setAttribute(name, next);
  return true;
};

function capsule(width: number, height: number, smile: number) {
  if (smile > .5) return "M-4 1Q-4 -3 0 -3Q4 -3 4 1A1.6 1.6 0 0 1 .8 1Q0 -1 -.8 1A1.6 1.6 0 0 1 -4 1";
  const x = n(width / 2), y = n(height / 2), r = Math.min(x, y);
  const corner = `A${r} ${r} 0 0 1`;
  return `M${r-x} ${-y}H${x-r}${corner} ${x} ${r-y}V${y-r}${corner} ${x-r} ${y}H${r-x}${corner} ${-x} ${y-r}V${r-y}${corner} ${r-x} ${-y}Z`;
}

export function draw(face: Face, ms = clock()) {
  const still = reducedMotion();
  const pose = still || face.activity ? stillPose(face.animator.mood) : face.animator.pose(face.mascot, ms, face.eyes, face.head);
  const live = !still && face.activity ? face.motion?.frame(ms, face.activity) : undefined;
  const look = live ?? (face.activity ? expression(face.activity, 0) : moodExpression(face.mascot, face.animator.mood, pose));
  const blink = live?.blink ?? (face.activity ? 0 : pose.blink);
  const size = live?.size ?? look.core;
  const spread = n(size * (1 + look.squash));
  const rise = n(size * (1 - look.squash));
  const morph = live?.morph ?? 0;
  let changed = attr(face.body, "transform", `translate(${n(live?.x ?? 0)} ${n(-look.lift)}) rotate(${n(look.roll)}) scale(${spread} ${rise})`);
  changed = attr(face.body, "opacity", n(1 - morph ** 3)) || changed;
  changed = attr(face.eyesGroup, "opacity", n(look.eyes)) || changed;
  const fit = Math.min(1, face.mascot.a * (1 - face.mascot.taper * .67) / .71);
  for (const [index, pupil] of face.pupils.entries()) {
    const side = index === 0 ? -1 : 1;
    const profile = face.mascot.eyes[index]!;
    const x = (look.gaze + side * look.gap / 2) * fit;
    const y = look.y * Math.min(1, face.mascot.b / .67);
    const perspective = 1 - .16 * Math.pow(x / 16, 2);
    const offset = side * look.asymmetry;
    const height = Math.max(1.8, (look.height * (1 - offset * .52) * (1 - .05 * Math.pow(x / 15, 2))
      + (profile.h - face.mascot.eyes[0]!.h) * 14) * (1 - blink) * (.65 + .35 * fit));
    const width = (look.width * perspective * (1 + offset) + blink * 1.1 + (profile.w - face.mascot.eyes[0]!.w) * 11) * (.24 + .76 * fit);
    changed = attr(pupil, "d", capsule(width, height, look.smile)) || changed;
    changed = attr(pupil, "transform", `translate(${n(x)} ${n(y + offset * 2)}) rotate(${n(look.tilt - side * look.cant)})`) || changed;
  }
  if (!face.activity) return changed;
  const decorated = morph > 0 || look.orbit > .001 || look.radar > .001;
  changed = attr(face.decoration, "opacity", decorated ? 1 : 0) || changed;
  if (!decorated) return changed;
  const time = still ? 0 : ms / 1000;
  for (let i = 0; i < 3; i++) {
    const dot = live?.dots[i];
    const node = face.decoration.children[i]!;
    const angle = time * 2.7 + i * .43;
    const orbit = look.orbit * (i + 1) * .42;
    const x = (dot?.x ?? 0) + Math.cos(angle) * 15 * look.orbit;
    const y = (dot?.y ?? 0) + Math.sin(angle) * 15 * look.orbit;
    changed = attr(node, "transform", `translate(${n(x)} ${n(y)})`) || changed;
    changed = attr(node, "r", n((dot?.size ?? 0) * 4.4 + orbit)) || changed;
    changed = attr(node, "opacity", n(1 - look.orbit * (.75 - i * .35))) || changed;
  }
  for (let i = 0; i < 2; i++) {
    const ring = face.decoration.children[3 + i]!;
    const progress = (time / 1.65 + .5 * i + .16) % 1;
    changed = attr(ring, "r", n(11 + 9 * progress)) || changed;
    changed = attr(ring, "opacity", n(look.radar * .65 * (1 - progress) ** 2)) || changed;
  }
  return changed;
}

function tick(now: number) {
  frame = null;
  const dt = last ? Math.min(64, now - last) : 16;
  last = now;
  const ms = now - epoch;
  for (const face of live) {
    if (!face.visible) continue;
    if (pointerMoved) {
      const box = face.svg.getBoundingClientRect();
      face.target = pointer
        ? [
            Math.max(-1, Math.min(1, (pointer[0] - (box.left + box.width / 2)) / LOOK_REACH)),
            Math.max(-1, Math.min(1, (pointer[1] - (box.top + box.height / 2)) / LOOK_REACH)),
          ]
        : [0, 0];
    }
    // Eased by elapsed time, so the follow feels the same at any frame rate.
    const ease = (from: Point, span: number): Point => {
      const k = 1 - Math.exp(-dt / span);
      return [from[0] + (face.target[0] - from[0]) * k, from[1] + (face.target[1] - from[1]) * k];
    };
    face.eyes = ease(face.eyes, EYES_FOLLOW_MS);
    face.head = ease(face.head, HEAD_FOLLOW_MS);
    draw(face, ms);
  }
  pointerMoved = false;
  wake();
}

/** Start the loop if anything visible could move; otherwise let it stop. */
export function wake() {
  if (frame !== null) return;
  const hidden = typeof document !== "undefined" && document.hidden;
  if (hidden || reducedMotion() || ![...live].some(face => face.visible) || typeof requestAnimationFrame !== "function") {
    last = 0;
    return;
  }
  frame = requestAnimationFrame(tick);
}

function listen() {
  if (listening || typeof window === "undefined") return;
  listening = true;
  window.addEventListener("pointermove", event => { pointer = [event.clientX, event.clientY]; pointerMoved = true; }, { passive: true });
  document.documentElement.addEventListener("pointerleave", () => { pointer = null; pointerMoved = true; });
  window.addEventListener("blur", () => { pointer = null; pointerMoved = true; });
  document.addEventListener("visibilitychange", wake);
  if (typeof matchMedia === "function") matchMedia("(prefers-reduced-motion: reduce)").addEventListener("change", () => {
    for (const face of live) draw(face);
    wake();
  });
  if (typeof IntersectionObserver === "function") observer = new IntersectionObserver(entries => {
    for (const entry of entries) {
      for (const face of live) if (face.svg === entry.target) face.visible = entry.isIntersecting;
    }
    wake();
  });
}

export function attach(svg: SVGSVGElement, mascot: Mascot, mood: Mood, activity?: Activity) {
  const face: Face = {
    svg, mascot, activity,
    body: svg.children[0] as SVGGElement,
    eyesGroup: svg.querySelector<SVGGElement>(".zp-eyes")!,
    pupils: Array.from(svg.querySelectorAll<SVGPathElement>(".zp-eyes path")),
    decoration: svg.children[1] as SVGGElement,
    animator: new Animator(mood),
    motion: activity ? new ActivityMotion(activity, clock()) : undefined,
    eyes: [0, 0], head: [0, 0], target: [0, 0], visible: !observer,
  };
  listen();
  live.add(face);
  observer?.observe(svg);
  draw(face);
  wake();
  return {
    detach: () => {
      live.delete(face);
      observer?.unobserve(svg);
      if (frame !== null && ![...live].some(other => other.visible) && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(frame);
        frame = null;
        last = 0;
      }
    },
    update: (next: Mascot, nextMood: Mood, nextActivity?: Activity) => {
      if (next !== face.mascot) face.animator = new Animator(nextMood);
      face.mascot = next;
      face.animator.set(next, nextMood, clock(), face.eyes, face.head);
      if (nextActivity && !face.activity) face.motion = new ActivityMotion(nextActivity, clock());
      face.activity = nextActivity;
      draw(face);
      wake();
    },
  };
}

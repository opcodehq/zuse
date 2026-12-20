// Moves every mascot on the page from one loop, which stops when none is
// visible.
import { actOf, Animator, EYES_FOLLOW_MS, HEAD_FOLLOW_MS, stillPose, type Act, type Mascot, type Mood } from "./mascot-motion";
import { cssColor, draw as layersOf, svgPath } from "./mascot-draw";
import type { Point } from "./mascot-shapes";
import type { Activity } from "../transcript/turn-activity";

export type Face = {
  svg: SVGSVGElement;
  paths: SVGPathElement[];
  mascot: Mascot;
  /** 0xRRGGBB. */
  color: number;
  act: Act;
  animator: Animator;
  eyes: Point;
  head: Point;
  target: Point;
  visible: boolean;
  /** Milliseconds between frames, and when the last one was. */
  gap: number;
  drawn: number;
};

/** Mascots smaller than this, in CSS pixels, look the same at 30 frames a second. */
const SMALL = 64;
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

/** Draw `face` as it is at `ms`, touching only what changed since it was last drawn. */
export function draw(face: Face, ms = clock()) {
  const pose = reducedMotion() ? stillPose(face.mascot, face.act) : face.animator.pose(ms / 1000, face.eyes, face.head);
  const layers = layersOf(pose, face.color);
  let changed = false;
  for (const [i, layer] of layers.entries()) {
    let path = face.paths[i];
    if (!path) {
      path = document.createElementNS("http://www.w3.org/2000/svg", "path");
      face.paths.push(path);
      face.svg.append(path);
    }
    for (const [name, value] of [["d", svgPath(layer)], ["fill", cssColor(layer.color)], ["opacity", String(Math.round(layer.alpha * 100) / 100)]] as const) {
      if (path.getAttribute(name) === value) continue;
      path.setAttribute(name, value);
      changed = true;
    }
  }
  // Spare paths stay, emptied, for the next act that needs them.
  for (const path of face.paths.slice(layers.length)) {
    if (!path.getAttribute("d")) continue;
    path.setAttribute("d", "");
    changed = true;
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
    if (ms - face.drawn < face.gap) continue;
    face.drawn = ms;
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

export function attach(svg: SVGSVGElement, mascot: Mascot, color: number, mood: Mood, activity?: Activity) {
  const act = actOf(mood, activity);
  const size = Number(svg.getAttribute("width")) || SMALL;
  const face: Face = {
    svg, mascot, color, act,
    paths: Array.from(svg.querySelectorAll("path")),
    animator: new Animator(mascot, act, clock() / 1000),
    eyes: [0, 0], head: [0, 0], target: [0, 0], visible: !observer,
    // A little under two screen frames, so a frame that comes early still counts.
    gap: size < SMALL ? 30 : 0, drawn: -1000,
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
    update: (next: Mascot, nextColor: number, nextMood: Mood, nextActivity?: Activity) => {
      const now = clock() / 1000;
      const nextAct = actOf(nextMood, nextActivity);
      if (next !== face.mascot) face.animator = new Animator(next, nextAct, now);
      else face.animator.set(nextAct, now, face.eyes, face.head);
      Object.assign(face, { mascot: next, color: nextColor, act: nextAct });
      draw(face);
      wake();
    },
  };
}

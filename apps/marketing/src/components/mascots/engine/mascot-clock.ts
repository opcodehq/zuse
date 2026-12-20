// Copied from apps/web-solid/src/features/interns by scripts/sync-mascots.mjs. Do not edit.
// Moves every mascot on the page from one loop, which stops when none is
// visible.
import { actOf, Animator, EYES_FOLLOW_MS, HEAD_FOLLOW_MS, stillPose, type Act, type Mascot, type Mood } from "./mascot-motion";
import type { Pose } from "./mascot-pose";
import { cssColor, draw as layersOf, light, svgPath, type Layer } from "./mascot-draw";
import type { Point } from "./mascot-shapes";
import type { MascotStyle } from "./types";
import type { Activity } from "./types";

export type Face = {
  svg: SVGSVGElement;
  paths: SVGPathElement[];
  /** One gradient per lit surface, when drawn in 3D. */
  lights: SVGRadialGradientElement[];
  mascot: Mascot;
  /** 0xRRGGBB. */
  color: number;
  style: MascotStyle;
  act: Act;
  animator: Animator;
  eyes: Point;
  head: Point;
  target: Point;
  visible: boolean;
  /** Milliseconds between frames, and when the last one was. */
  gap: number;
  drawn: number;
  /** What is on screen, to skip drawing it again. */
  shown?: { pose: Pose; color: number; style: MascotStyle };
};

/** Mascots smaller than this, in CSS pixels, look the same at 30 frames a second. */
const SMALL = 64;
/** How far the pointer must be, in CSS pixels, for a full turn. */
const LOOK_REACH = 360;
const live = new Set<Face>();
const epoch = typeof performance === "undefined" ? 0 : performance.now();
let frame: number | null = null;
let timer: ReturnType<typeof setTimeout> | null = null;
let last = 0;
let pointer: Point | null = null;
let pointerMoved = false;
let observer: IntersectionObserver | null = null;
let listening = false;

export const reducedMotion = () => typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
export const clock = () => (typeof performance === "undefined" ? Date.now() : performance.now()) - epoch;
/** Whether the loop is scheduled; for tests. */
export const running = () => frame !== null || timer !== null;
export const liveCount = () => live.size;

function same(a: unknown, b: unknown): boolean {
  if (typeof a !== "object" || typeof b !== "object" || !a || !b) return a === b;
  const [x, y] = [a, b] as Record<string, unknown>[];
  const keys = Object.keys(x!);
  return keys.length === Object.keys(y!).length && keys.every(key => same(x![key], y![key]));
}

const node = <K extends keyof SVGElementTagNameMap>(name: K) => document.createElementNS("http://www.w3.org/2000/svg", name);
let ids = 0;
/** Point the face's `i`th gradient at `layer`; returns the fill that uses it. */
function shade(face: Face, i: number, layer: Layer) {
  let gradient = face.lights[i];
  if (!gradient) {
    gradient = node("radialGradient");
    gradient.id = `zp-light-${ids++}`;
    gradient.setAttribute("gradientUnits", "userSpaceOnUse");
    gradient.append(...light(layer).stops.map(() => node("stop")));
    face.lights.push(gradient);
    face.svg.append(gradient);
  }
  const { x, y, r, stops } = light(layer);
  for (const [name, value] of [["cx", x], ["cy", y], ["r", r]] as const) gradient.setAttribute(name, value.toFixed(1));
  for (const [k, [at, color]] of stops.entries()) {
    const stop = gradient.children[k]!;
    if (stop.getAttribute("stop-color") === color) continue;
    stop.setAttribute("offset", String(at));
    stop.setAttribute("stop-color", color);
  }
  return `url(#${gradient.id})`;
}

/** Draw `face` as it is at `ms`, touching only what changed since it was last drawn. */
export function draw(face: Face, ms = clock()) {
  const pose = reducedMotion() ? stillPose(face.mascot, face.act) : face.animator.pose(ms / 1000, face.eyes, face.head);
  if (face.shown?.color === face.color && face.shown.style === face.style && same(face.shown.pose, pose)) return false;
  face.shown = { pose, color: face.color, style: face.style };
  const layers = layersOf(pose, face.color);
  let changed = false, lit = 0;
  for (const [i, layer] of layers.entries()) {
    let path = face.paths[i];
    if (!path) {
      path = node("path");
      face.paths.push(path);
      face.svg.append(path);
    }
    const fill = face.style === "solid" && layer.lit ? shade(face, lit++, layer) : cssColor(layer.color);
    for (const [name, value] of [["d", svgPath(layer)], ["fill", fill], ["opacity", String(Math.round(layer.alpha * 100) / 100)]] as const) {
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
      // Arrive, rather than creep closer forever and never hold still.
      const toward = (a: number, b: number) => (Math.abs(b - a) < 0.002 ? b : a + (b - a) * k);
      return [toward(from[0], face.target[0]), toward(from[1], face.target[1])];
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
  if (frame !== null || timer !== null) return;
  const hidden = typeof document !== "undefined" && document.hidden;
  if (hidden || reducedMotion() || ![...live].some(face => face.visible) || typeof requestAnimationFrame !== "function") {
    last = 0;
    return;
  }
  // Wait out most of the gap first, so a fast screen isn't asked for frames nobody draws.
  const gap = Math.min(...[...live].filter(face => face.visible).map(face => face.gap));
  timer = setTimeout(() => {
    timer = null;
    frame = requestAnimationFrame(tick);
  }, gap - 5);
}

function stop() {
  if (timer !== null) clearTimeout(timer);
  if (frame !== null) cancelAnimationFrame(frame);
  timer = frame = null;
  last = 0;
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

export function attach(svg: SVGSVGElement, mascot: Mascot, color: number, mood: Mood, activity?: Activity, style: MascotStyle = "flat") {
  const act = actOf(mood, activity);
  const size = Number(svg.getAttribute("width")) || SMALL;
  const face: Face = {
    svg, mascot, color, style, act, lights: [],
    paths: Array.from(svg.querySelectorAll("path")),
    animator: new Animator(mascot, act, clock() / 1000),
    eyes: [0, 0], head: [0, 0], target: [0, 0], visible: !observer,
    // 30 or 60 frames a second, less a little so a frame that comes early still counts.
    gap: size < SMALL ? 30 : 14, drawn: -1000,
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
      if (![...live].some(other => other.visible)) stop();
    },
    update: (next: Mascot, nextColor: number, nextMood: Mood, nextActivity?: Activity, nextStyle: MascotStyle = "flat") => {
      const now = clock() / 1000;
      const nextAct = actOf(nextMood, nextActivity);
      if (next !== face.mascot) face.animator = new Animator(next, nextAct, now);
      else face.animator.set(nextAct, now, face.eyes, face.head);
      Object.assign(face, { mascot: next, color: nextColor, style: nextStyle, act: nextAct });
      draw(face);
      wake();
    },
  };
}

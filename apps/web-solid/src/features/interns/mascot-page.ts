// The mascot on browser result pages (crates/browser-page). The server draws its
// still pose; this brings the same element to life with the app's own motion.
// `node scripts/build-mascot-page.mjs` bundles it into that crate.
import { attach, reducedMotion } from "./mascot-clock";
import type { Mood } from "./mascot-motion";
import { mascots } from "./mascots";

/** When the result shows, once the page has, and when it settles into the next mood. */
const SHOW_AT = 450;
const SETTLE_AT = SHOW_AT + 4600;
const svg = document.querySelector<SVGSVGElement>("svg.mascot");
const mascot = mascots.find(m => m.id === svg?.dataset.mascot);
if (svg && mascot) {
  const { mood, then } = svg.dataset as { mood: Mood; then?: Mood };
  const color = parseInt(svg.dataset.color!, 16);
  const still = reducedMotion();
  const face = attach(svg, mascot, color, still ? mood : "awake");
  if (!still) setTimeout(() => face.update(mascot, color, mood), SHOW_AT);
  if (then && !still) setTimeout(() => face.update(mascot, color, then), SETTLE_AT);
}

import { raster, rest } from "./mascot-motion";
import type { Mascot } from "./mascots";

const cache = new Map<Mascot, string>();
const grid = 28;
const step = 42 / grid;

export function mascotOutline(mascot: Mascot) {
  const cached = cache.get(mascot);
  if (cached) return cached;
  const cells = raster({ ...mascot, dy: 0, eyes: [] }, grid, rest());
  const left: string[] = [], right: string[] = [];
  for (let row = 0; row < grid; row++) {
    const first = cells.slice(row * grid, (row + 1) * grid).indexOf("body");
    if (first < 0) continue;
    const x = (grid / 2 - first) * step;
    const y = (row - grid / 2) * step;
    left.push(`${-x} ${y}`, `${-x} ${y + step}`);
    right.push(`${x} ${y}`, `${x} ${y + step}`);
  }
  const outline = `M${left.concat(right.reverse()).join("L")}Z`;
  cache.set(mascot, outline);
  return outline;
}

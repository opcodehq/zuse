// The cup of a computer that is kept awake: hot, with steam that dissolves through the ordered dither as it rises.
// Desktop's crates/ui/src/hot_coffee.rs, drawn the same way.
import { Icon } from "./Icon";
import { motion, useLoader, viewportThreshold } from "./loaders";

/** The icon's own box, which the numbers below are in. */
const BOX = 24;
/** The steam goes from the cup's rim to a little above the icon. */
const RIM = 8.2;
const TOP = -5;
const LOOP_S = 3.2;
/** The frame that shows without motion. */
const STILL = 0.6;
const TAU = Math.PI * 2;
const WISPS = [[7.4, 0], [12.6, 0.18]] as const;

/** How dense the steam is at height `rise` (0 at the rim, 1 at the top). `t` runs from 0 to 1 and repeats without a seam. */
function steam(x: number, rise: number, t: number) {
  let density = 0;
  for (const [wisp, phase] of WISPS) {
    const sway = (0.3 + 1.5 * rise) * Math.sin(TAU * (rise * 0.8 - t + phase));
    const off = (x - wisp - sway) / (0.95 + 0.7 * rise);
    const puff = 0.7 + 0.3 * Math.sin(TAU * (rise * 1.1 - 2 * t + phase * 3));
    density += Math.exp(-off * off) * puff * Math.min(1, rise * 7) * (1 - rise) ** 0.7;
  }
  return Math.min(1, density);
}

export function HotCoffee(props: { size: number }) {
  let root: HTMLSpanElement | undefined;
  let canvas: HTMLCanvasElement | undefined;
  useLoader(
    () => root,
    () => 66,
    () => motion() === "full",
    (seconds) => {
      const ctx = canvas?.getContext("2d");
      if (!canvas || !ctx || !root) return;
      // One dither cell is one device pixel.
      const dpr = window.devicePixelRatio || 1;
      const unit = (props.size * dpr) / BOX;
      canvas.width = Math.ceil(BOX * unit);
      canvas.height = Math.ceil((RIM - TOP) * unit);
      canvas.style.width = `${canvas.width / dpr}px`;
      canvas.style.top = `${(TOP * unit) / dpr}px`;
      // Read each frame: the colour follows hover.
      ctx.fillStyle = getComputedStyle(root).color;
      const t = seconds === null ? STILL : (seconds / LOOP_S) % 1;
      for (let y = 0; y < canvas.height; y++) {
        const rise = (RIM - TOP - (y + 0.5) / unit) / (RIM - TOP);
        if (rise < 0) break;
        for (let x = 0; x < canvas.width; x++) {
          const density = steam((x + 0.5) / unit, rise, t);
          if (density <= viewportThreshold(x, y) * (0.2 + 0.7 * rise)) continue;
          ctx.globalAlpha = Math.min(1, density * 1.15);
          ctx.fillRect(x, y, 1, 1);
        }
      }
    },
  );
  return (
    <span ref={root} class="hot-coffee">
      <Icon name="coffee" size={props.size} />
      <canvas ref={canvas} aria-hidden="true" />
    </span>
  );
}

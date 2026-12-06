// The setup flow's art panel: a Bayer-dithered field in the app's dither ink, drawn on 3px cells.
// Colours come from theme variables, so both themes repaint from the same tones.
import { resolvedTheme } from "@/shell/theme";
import { createEffect, createSignal, onSettled } from "solid-js";

const BAYER = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
const CELL = 3;
const smooth = (edge0: number, edge1: number, x: number) => {
  const t = Math.min(1, Math.max(0, (x - edge0) / (edge1 - edge0)));
  return t * t * (3 - 2 * t);
};

/** 0..1 coverage at a point: one soft diagonal ribbon with faint streaks, fading out towards the top left.
 *  Each step's seed shifts the ribbon a little, so moving through setup feels like progress. */
function field(x: number, y: number, w: number, h: number, seed: number) {
  const u = x / w;
  const v = y / h;
  const centre = 0.98 - 0.62 * u - 0.035 * seed + 0.03 * Math.sin(u * 5 + seed);
  const ribbon = Math.exp(-(((v - centre) / 0.2) ** 2));
  const streaks = 0.82 + 0.18 * Math.sin((u * 1.4 + v) * 46);
  return ribbon * streaks * (0.3 + 0.7 * smooth(0, 0.9, u));
}

export function OnboardingArt(props: { seed?: number }) {
  let host: HTMLDivElement | undefined;
  let canvas: HTMLCanvasElement | undefined;
  const [size, setSize] = createSignal({ w: 0, h: 0 });
  onSettled(() => {
    const observer = new ResizeObserver(([entry]) => setSize({ w: Math.floor(entry?.contentRect.width ?? 0), h: Math.floor(entry?.contentRect.height ?? 0) }));
    observer.observe(host!);
    return () => observer.disconnect();
  });
  createEffect(() => [size(), resolvedTheme(), props.seed ?? 0] as const, ([{ w, h }, , seed]) => {
    if (!canvas || w <= 0 || h <= 0) return;
    const dpr = Math.max(1, window.devicePixelRatio || 1);
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    const color = (css: string) => { canvas!.style.color = css; return getComputedStyle(canvas!).color; };
    const ink = color("var(--dither-ink)");
    const faint = color("var(--text-faint)");
    for (let y = 0; y < h; y += CELL) {
      for (let x = 0; x < w; x += CELL) {
        const value = field(x, y, w, h, seed);
        const threshold = (BAYER[((y / CELL) % 4) * 4 + ((x / CELL) % 4)]! + 0.5) / 16;
        const strong = value > threshold + 0.12;
        if (!strong && value <= threshold * 0.6) continue;
        ctx.fillStyle = strong ? ink : faint;
        ctx.globalAlpha = strong ? 0.85 : 0.22;
        ctx.fillRect(x, y, CELL - 1, CELL - 1);
      }
    }
    ctx.globalAlpha = 1;
  });
  return (
    <div class="ob-art" ref={element => { host = element; }} aria-hidden="true">
      <canvas ref={element => { canvas = element; }} />
    </div>
  );
}

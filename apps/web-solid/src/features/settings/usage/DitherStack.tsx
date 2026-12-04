// A stacked share bar in the app's ordered-dither style: one coloured run per segment on 2px cells,
// each densest at its leading edge, over the meters' sparse dotted track (cloud/Dither.tsx).
import { createEffect, createSignal, onSettled } from "solid-js";
import { resolvedTheme } from "@/shell/theme";
import { CELL, meterCell, stackSpans } from "@/features/plugins-cloud/cloud/ditherCells";

export type Segment = { fraction: number; color: string };

export function DitherStack(props: { segments: Segment[]; height?: number; label: string }) {
  let host: HTMLDivElement | undefined;
  let canvas: HTMLCanvasElement | undefined;
  const [width, setWidth] = createSignal(0);
  const height = () => props.height ?? 8;
  onSettled(() => {
    const observer = new ResizeObserver(([entry]) => setWidth(Math.floor(entry?.contentRect.width ?? 0)));
    observer.observe(host!);
    return () => observer.disconnect();
  });
  createEffect(() => [width(), height(), resolvedTheme(), props.segments.map(s => `${s.fraction}:${s.color}`).join()] as const, ([w, h]) => {
    if (!canvas || w <= 0) return;
    const dpr = Math.max(1, window.devicePixelRatio || 1);
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
    canvas.style.width = `${w}px`;
    canvas.style.height = `${h}px`;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    const resolve = (css: string) => { canvas!.style.color = css; return getComputedStyle(canvas!).color; };
    const columns = Math.floor(w / CELL);
    const rows = Math.floor(h / CELL);
    let start = 0;
    const spans = stackSpans(props.segments.map(segment => segment.fraction), columns);
    for (const [index, segment] of props.segments.entries()) {
      const { start: at, span } = spans[index]!;
      start = at + span;
      if (span === 0) continue;
      // A one-cell gap separates runs; tiny segments still show a single column.
      const run = Math.max(1, span - 1);
      ctx.fillStyle = resolve(segment.color);
      for (let y = 0; y < rows; y++) for (let x = 0; x < run; x++) {
        const kind = meterCell(x, y, run);
        if (kind === "empty" || kind === "track") continue;
        ctx.globalAlpha = kind === "on" ? 1 : 0.25;
        ctx.fillRect((at + x) * CELL, y * CELL, CELL, CELL);
      }
    }
    ctx.fillStyle = resolve("var(--text-muted)");
    for (let y = 0; y < rows; y++) for (let x = start; x < columns; x++) {
      if (meterCell(x, y, 0) !== "track") continue;
      ctx.globalAlpha = 0.3;
      ctx.fillRect(x * CELL, y * CELL, CELL, CELL);
    }
  });
  return <div ref={el => (host = el)} class="pc-dither" style={{ height: `${height()}px` }} role="img" aria-label={props.label}>
    <canvas ref={el => (canvas = el)} aria-hidden="true" />
  </div>;
}

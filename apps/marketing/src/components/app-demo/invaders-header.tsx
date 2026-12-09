"use client";
// The desktop's new-thread arcade band (crates/ui/src/arcade.rs): rows of
// invaders dissolving toward the heading above a sliding ship.
import { useEffect, useRef } from "react";

const PIXEL = 2;
const PITCH = 46;
const ROWS = 3;
const TOP = 20;
const ROW_GAP = 34;
const MARGIN = 30;
const SWAY = 15;
const SWAY_SPEED = 9;
const GAPS = 17;
const SHIP_OFFSET = 34;
const SHOT_SPEED = 150;
const SHOT_EVERY = 2.2;
const INVADER_W = 11 * PIXEL;
/** Repaint cadence: the scene moves a few pixels a second, so 30fps is plenty. */
const FRAME_MS = 1000 / 30;
const BAYER_4 = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
const INVADER = [
	[
		"..#.....#..",
		"...#...#...",
		"..#######..",
		".##.###.##.",
		"###########",
		"#.#######.#",
		"#.#.....#.#",
		"...##.##...",
	],
	[
		"..#.....#..",
		"#..#...#..#",
		"#.#######.#",
		"###.###.###",
		"###########",
		".#########.",
		"..#.....#..",
		".#.......#.",
	],
];
const SHIP = [".....#.....", "....###....", ".#########.", "###########"];

const bayer = (x: number, y: number) =>
	BAYER_4[(y & 3) * 4 + (x & 3)] / 16 + 0.5 / 16;

const alive = (column: number, row: number) => {
	const hash =
		(Math.imul(column, 2_654_435_761) + Math.imul(row + 1, 40_503)) >>> 0;
	return ((hash ^ (hash >>> 13)) >>> 0) % 100 >= GAPS;
};

const sway = (elapsed: number) => {
	const travel = SWAY * 2;
	const phase = (elapsed * SWAY_SPEED) % (travel * 2);
	return (phase < travel ? phase : travel * 2 - phase) - SWAY;
};

const shipX = (width: number, elapsed: number) =>
	width / 2 + Math.sin(elapsed * 0.6) * width * 0.36;

function paint(
	ctx: CanvasRenderingContext2D,
	width: number,
	height: number,
	elapsed: number,
) {
	const offsetX = sway(elapsed);
	const sprite = INVADER[Math.floor(elapsed * 1.6) % 2];
	const columns = Math.max(0, Math.floor((width - MARGIN * 2) / PITCH));
	const center = (width - MARGIN * 2 - columns * PITCH) / 2;
	for (let row = 0; row < ROWS; row++) {
		const y = TOP + row * ROW_GAP;
		const density = Math.min(1, Math.max(0, (1 - y / height) / 0.7));
		ctx.globalAlpha = 0.2 - row * 0.04;
		for (let column = 0; column < columns; column++) {
			if (!alive(column, row)) continue;
			const x = MARGIN + center + column * PITCH + offsetX;
			for (let j = 0; j < sprite.length; j++) {
				const line = sprite[j];
				for (let i = 0; i < line.length; i++) {
					if (line[i] === "#" && density > bayer(i, j)) {
						ctx.fillRect(x + i * PIXEL, y + j * PIXEL, PIXEL, PIXEL);
					}
				}
			}
		}
	}
	ctx.globalAlpha = 0.16;
	const ship = shipX(width, elapsed);
	for (let j = 0; j < SHIP.length; j++) {
		for (let i = 0; i < SHIP[j].length; i++) {
			if (SHIP[j][i] === "#") {
				ctx.fillRect(
					ship + i * PIXEL,
					height - SHIP_OFFSET + j * PIXEL,
					PIXEL,
					PIXEL,
				);
			}
		}
	}
	const age = elapsed % SHOT_EVERY;
	const shotY = height - SHIP_OFFSET - age * SHOT_SPEED;
	if (shotY > TOP + ROW_GAP * ROWS) {
		ctx.globalAlpha = 0.3;
		ctx.fillRect(shipX(width, elapsed - age) + INVADER_W / 2 - 1, shotY, 2, 8);
	}
	ctx.globalAlpha = 1;
}

export function InvadersHeader({ className }: { className?: string }) {
	const canvasRef = useRef<HTMLCanvasElement>(null);

	useEffect(() => {
		const canvas = canvasRef.current;
		const ctx = canvas?.getContext("2d");
		if (!canvas || !ctx) return;
		const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
		const start = performance.now();
		let frame = 0;
		let lastPaint = 0;
		let visible = false;
		let color = "";

		const draw = (now: number) => {
			const dpr = window.devicePixelRatio || 1;
			const width = canvas.clientWidth;
			const height = canvas.clientHeight;
			const w = Math.round(width * dpr);
			const h = Math.round(height * dpr);
			if (canvas.width !== w) canvas.width = w;
			if (canvas.height !== h) canvas.height = h;
			ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
			ctx.clearRect(0, 0, width, height);
			ctx.fillStyle = color;
			// A frame timestamp can precede `start`; never run the clock backwards.
			const elapsed = reduceMotion.matches
				? 4
				: Math.max(0, (now - start) / 1000);
			paint(ctx, width, height, elapsed);
		};
		const loop = (now: number) => {
			frame = 0;
			if (!visible) return;
			if (now - lastPaint >= FRAME_MS) {
				lastPaint = now;
				draw(now);
			}
			if (!reduceMotion.matches) frame = requestAnimationFrame(loop);
		};
		const restart = () => {
			color = getComputedStyle(canvas).color;
			lastPaint = 0;
			if (!frame) frame = requestAnimationFrame(loop);
		};

		const intersection = new IntersectionObserver(([entry]) => {
			visible = entry?.isIntersecting ?? false;
			if (visible) restart();
		});
		const resize = new ResizeObserver(restart);
		// A theme flip changes the canvas color without resizing it.
		const themeObserver = new MutationObserver(restart);
		const root = canvas.closest("[data-zuse-demo]");
		intersection.observe(canvas);
		resize.observe(canvas);
		if (root) {
			themeObserver.observe(root, {
				attributes: true,
				attributeFilter: ["data-theme"],
			});
		}
		reduceMotion.addEventListener("change", restart);
		return () => {
			cancelAnimationFrame(frame);
			intersection.disconnect();
			resize.disconnect();
			themeObserver.disconnect();
			reduceMotion.removeEventListener("change", restart);
		};
	}, []);

	return <canvas ref={canvasRef} aria-hidden className={className} />;
}

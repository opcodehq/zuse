// Writes src/components/pages/pixel-icons.ts: the site's menu and page icons,
// in the desktop app's dithered pixel style (16×16, solid outline, checkered
// fill at .22). Glyphs the app already has are copied from
// crates/ui/assets/icons/dither-*.svg; the rest are drawn here from shapes.
//
//   node scripts/pixel-icons.mjs

import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const APP_ICONS = join(here, "../../../crates/ui/assets/icons");
const OUT = join(here, "../src/components/pages/pixel-icons.ts");

const N = 16;
const EMPTY = 0;
const FILL = 1; // checkered: half solid, half at .22
const SOLID = 2;

const grid = () => Array.from({ length: N }, () => new Array(N).fill(EMPTY));
const set = (g, x, y, v) => {
	if (x >= 0 && x < N && y >= 0 && y < N) g[y][x] = v;
};

/** Fill a shape (inside(x, y) on pixel centers) and outline its edge. */
function shape(g, inside, { outline = true } = {}) {
	const mask = grid();
	for (let y = 0; y < N; y++) for (let x = 0; x < N; x++) if (inside(x + 0.5, y + 0.5)) mask[y][x] = 1;
	for (let y = 0; y < N; y++)
		for (let x = 0; x < N; x++) {
			if (!mask[y][x]) continue;
			const edge = [
				[1, 0],
				[-1, 0],
				[0, 1],
				[0, -1],
			].some(([dx, dy]) => !mask[y + dy]?.[x + dx]);
			set(g, x, y, outline && edge ? SOLID : FILL);
		}
}
/** Empty out a shape, plus a one-pixel gap around it, before drawing over it. */
function clear(g, inside, gap = 1) {
	for (let y = 0; y < N; y++)
		for (let x = 0; x < N; x++) {
			let hit = false;
			for (let dy = -gap; dy <= gap && !hit; dy++)
				for (let dx = -gap; dx <= gap && !hit; dx++) if (inside(x + dx + 0.5, y + dy + 0.5)) hit = true;
			if (hit) g[y][x] = EMPTY;
		}
}
const and = (a, b) => (x, y) => a(x, y) && b(x, y);
const or = (a, b) => (x, y) => a(x, y) || b(x, y);
const disc = (cx, cy, r) => (x, y) => (x - cx) ** 2 + (y - cy) ** 2 <= r * r;
const rect = (x0, y0, x1, y1) => (x, y) => x >= x0 && x <= x1 + 1 && y >= y0 && y <= y1 + 1;
function poly(points) {
	return (x, y) => {
		let inside = false;
		for (let i = 0, j = points.length - 1; i < points.length; j = i++) {
			const [xi, yi] = points[i];
			const [xj, yj] = points[j];
			if (yi > y !== yj > y && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) inside = !inside;
		}
		return inside;
	};
}
/** Pixels on a list of [x, y] cells. */
const cells = (g, list, v = SOLID) => {
	for (const [x, y] of list) set(g, x, y, v);
};
const hline = (g, x0, x1, y, v = SOLID) => {
	for (let x = x0; x <= x1; x++) set(g, x, y, v);
};
const vline = (g, x, y0, y1, v = SOLID) => {
	for (let y = y0; y <= y1; y++) set(g, x, y, v);
};

const DRAW = {
	agents(g) {
		shape(g, rect(1, 2, 6, 13));
		shape(g, rect(9, 2, 14, 13));
	},
	clock(g) {
		shape(g, disc(8, 8, 7.6));
		vline(g, 7, 3, 8, EMPTY);
		vline(g, 8, 3, 8, EMPTY);
		hline(g, 7, 11, 8, EMPTY);
		hline(g, 7, 11, 9, EMPTY);
	},
	phone(g) {
		shape(g, rect(3, 0, 12, 15));
		hline(g, 4, 11, 1);
		hline(g, 4, 11, 13);
		hline(g, 4, 11, 14);
		cells(g, [[7, 14], [8, 14]], EMPTY);
	},
	team(g) {
		const backHead = disc(11.5, 4, 2.6);
		const back = and(disc(11.5, 14.5, 4.6), (x, y) => y <= 16);
		shape(g, backHead);
		shape(g, back);
		const front = or(disc(5.5, 6, 3.2), and(disc(5.5, 16.5, 5.6), (x, y) => y <= 16));
		clear(g, front);
		shape(g, disc(5.5, 6, 3.2));
		shape(g, and(disc(5.5, 16.5, 5.6), (x, y) => y <= 16));
	},

	review(g) {
		shape(g, disc(8, 8, 7.6));
		cells(g, [[4, 8], [5, 8], [5, 9], [6, 9], [6, 10], [7, 10], [7, 9], [8, 9], [8, 8], [9, 8], [9, 7], [10, 7], [10, 6], [11, 6], [11, 5]], EMPTY);
	},
	handoff(g) {
		hline(g, 1, 12, 4);
		hline(g, 1, 12, 5);
		cells(g, [[11, 2], [12, 3], [13, 4], [13, 5], [12, 6], [11, 7], [11, 3], [12, 4], [12, 5], [11, 6]]);
		hline(g, 3, 14, 10);
		hline(g, 3, 14, 11);
		cells(g, [[4, 8], [3, 9], [2, 10], [2, 11], [3, 12], [4, 13], [4, 9], [3, 10], [3, 11], [4, 12]]);
	},
	cursor(g) {
		shape(g, poly([[2, 1], [2, 14.5], [5.6, 11], [8.2, 15.5], [10.4, 14.4], [7.8, 10], [12.6, 10]]));
	},
	device(g) {
		shape(g, rect(0, 2, 10, 10));
		hline(g, 3, 7, 13);
		vline(g, 5, 11, 12);
		shape(g, rect(11, 5, 15, 15));
		hline(g, 12, 14, 14);
	},
	bug(g) {
		shape(g, disc(8, 4.4, 2.6));
		shape(g, poly([[4, 9], [5, 6.5], [11, 6.5], [12, 9], [12, 12], [10, 15], [6, 15], [4, 12]]));
		vline(g, 7, 7, 14, EMPTY);
		vline(g, 8, 7, 14, EMPTY);
		cells(g, [[1, 6], [2, 7], [3, 8], [14, 6], [13, 7], [12, 8], [1, 11], [2, 11], [3, 11], [14, 11], [13, 11], [12, 11], [2, 15], [3, 14], [13, 15], [12, 14]]);
	},
	layers(g) {
		shape(g, poly([[0.5, 9], [8, 12.6], [15.5, 9], [15.5, 11.4], [8, 15.2], [0.5, 11.4]]));
		const top = poly([[8, 0.8], [15.5, 4.8], [8, 8.8], [0.5, 4.8]]);
		clear(g, top);
		shape(g, top);
	},

	wrench(g) {
		const head = disc(11, 5, 4.6);
		const notch = poly([[10.2, 5.8], [14.2, 1.8], [17, 4.4], [13, 8.4]]);
		shape(g, poly([[1, 13.4], [7.6, 6.8], [9.4, 8.6], [2.8, 15.2]]));
		clear(g, head, 0);
		shape(g, and(head, (x, y) => !notch(x, y)));
	},

	spark(g) {
		shape(g, poly([[8, 0.5], [9.8, 6.2], [15.5, 8], [9.8, 9.8], [8, 15.5], [6.2, 9.8], [0.5, 8], [6.2, 6.2]]));
	},
	table(g) {
		shape(g, rect(0, 2, 15, 13));
		hline(g, 0, 15, 5);
		hline(g, 0, 15, 9);
		vline(g, 5, 2, 13);
	},
	list(g) {
		for (const y of [3, 7, 11]) {
			shape(g, rect(0, y, 1, y + 1));
			cells(g, [[0, y], [1, y], [0, y + 1], [1, y + 1]]);
			hline(g, 4, 15, y);
			hline(g, 4, 15, y + 1, FILL);
		}
	},
	code(g) {
		cells(g, [[4, 3], [3, 4], [2, 5], [1, 6], [0, 7], [0, 8], [1, 9], [2, 10], [3, 11], [4, 12], [4, 4], [3, 5], [2, 6], [1, 7], [1, 8], [2, 9], [3, 10], [4, 11]]);
		cells(g, [[11, 3], [12, 4], [13, 5], [14, 6], [15, 7], [15, 8], [14, 9], [13, 10], [12, 11], [11, 12], [11, 4], [12, 5], [13, 6], [14, 7], [14, 8], [13, 9], [12, 10], [11, 11]]);
		cells(g, [[9, 2], [9, 3], [9, 4], [8, 5], [8, 6], [8, 7], [7, 8], [7, 9], [7, 10], [6, 11], [6, 12], [6, 13]]);
	},
};

/** The desktop app's own glyphs, reused as they are. */
const COPY = {
	cloud: "dither-cloud",
	bolt: "dither-bolt",
	plug: "dither-plug",
	branch: "dither-branch",
	chat: "dither-chat",
	pen: "dither-pen",
	book: "dither-doc",
	terminal: "dither-term",
};

function toSvg(g) {
	const solid = [];
	const faint = [];
	for (let y = 0; y < N; y++)
		for (let x = 0; x < N; x++) {
			const v = g[y][x];
			if (v === EMPTY) continue;
			const rectPath = `M${x} ${y}h1v1h-1z`;
			if (v === SOLID || (x + y) % 2 === 0) solid.push(rectPath);
			else faint.push(rectPath);
		}
	return `<svg width="100%" height="100%" aria-hidden="true" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor" shape-rendering="crispEdges"><path d="${solid.join("")}"/><path fill-opacity=".22" d="${faint.join("")}"/></svg>`;
}

const icons = {};
for (const [name, draw] of Object.entries(DRAW)) {
	const g = grid();
	draw(g);
	icons[name] = toSvg(g);
}
for (const [name, file] of Object.entries(COPY)) {
	icons[name] = readFileSync(join(APP_ICONS, `${file}.svg`), "utf8")
		.trim()
		.replace(/\s(width|height)="[^"]*"/g, "")
		.replace("<svg", '<svg width="100%" height="100%" aria-hidden="true"');
}

const body = Object.keys(icons)
	.sort()
	.map((name) => `\t${JSON.stringify(name)}: ${JSON.stringify(icons[name])},`)
	.join("\n");
writeFileSync(
	OUT,
	`// Generated by scripts/pixel-icons.mjs. Do not edit by hand.
// Dithered 16×16 pixel icons in the desktop app's style.

export const PIXEL_ICONS = {
${body}
} as const;

export type PixelIconName = keyof typeof PIXEL_ICONS;
`,
);
console.log(`Wrote ${Object.keys(icons).length} icons to ${OUT}`);

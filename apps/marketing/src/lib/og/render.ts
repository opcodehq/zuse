import { initWasm, Resvg } from "@resvg/resvg-wasm";
import resvgWasm from "@resvg/resvg-wasm/index_bg.wasm?module";
import satori, { init as initSatori } from "satori/standalone";
import yogaWasm from "satori/yoga.wasm?module";
import { getPosts } from "@/lib/blog";
import icon from "./app-icon.png?inline";
import geistMedium from "./fonts/Geist-Medium.ttf?inline";
import geistRegular from "./fonts/Geist-Regular.ttf?inline";
import geistSemiBold from "./fonts/Geist-SemiBold.ttf?inline";
import glass from "./glass-dark.jpg?inline";
import { encodeOpaquePng } from "./png";
import { SITE_CARD_SIZE, SiteCard, type SiteCardMarks } from "./site-card";
import { OG_SIZES, OgImage, type OgPost, type OgVariant } from "./template";

// Runs while prerendering in workerd, which only runs WebAssembly imported as
// modules, so both wasm binaries come in through `?module` and fonts as data URLs.

const bytes = (dataUrl: string) => {
	const binary = atob(dataUrl.slice(dataUrl.indexOf(",") + 1));
	const out = new Uint8Array(binary.length);
	for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
	return out.buffer;
};

const FONTS = [
	{ name: "Geist", data: bytes(geistRegular), weight: 400 as const, style: "normal" as const },
	{ name: "Geist", data: bytes(geistMedium), weight: 500 as const, style: "normal" as const },
	{ name: "Geist", data: bytes(geistSemiBold), weight: 600 as const, style: "normal" as const },
];

let ready: Promise<unknown> | undefined;
// resvg keeps its instance across dev reloads of this module; a second init only means it is ready.
const initResvg = () =>
	initWasm(resvgWasm).catch((error: unknown) => {
		if (!String(error).includes("Already initialized")) throw error;
	});
const initialize = () => (ready ??= Promise.all([initSatori(yogaWasm), initResvg()]));

async function toPng(element: Parameters<typeof satori>[0], width: number, height: number): Promise<Uint8Array> {
	await initialize();
	const svg = await satori(element, { width, height, fonts: FONTS });
	const resvg = new Resvg(svg, { fitTo: { mode: "width", value: width } });
	const image = resvg.render();
	// The ground is opaque, so drop alpha and compress harder than resvg does.
	const png = await encodeOpaquePng(image.pixels, image.width, image.height);
	image.free();
	resvg.free();
	return png;
}

export async function renderOgPng(post: OgPost, variant: OgVariant = "og"): Promise<Uint8Array> {
	const { width, height } = OG_SIZES[variant];
	return toPng(OgImage({ post, variant, icon }), width, height);
}

// The marks the site card draws, from the same SVGs the landing page uses.
const BRAND_SVGS = import.meta.glob("../../assets/brands/*.svg", {
	query: "?raw",
	import: "default",
	eager: true,
}) as Record<string, string>;

const SITE_CARD_FILES: Record<keyof SiteCardMarks, string> = {
	zuse: "zuse-logo",
	claude: "claude-color",
	codex: "codex-color",
	antigravity: "antigravity-color",
	kiro: "kiro-color",
	devin: "devin-color",
	opencode: "opencode-mark",
	grok: "grok-mark",
};

/** An SVG as a data URL; monochrome marks take the card's light ink, since an <img> has no text color. */
const svgDataUrl = (file: string) => {
	const key = Object.keys(BRAND_SVGS).find((path) => path.endsWith(`/${file}.svg`));
	if (!key) throw new Error(`Missing brand mark ${file}.svg`);
	const markup = BRAND_SVGS[key].replace(/<title>.*?<\/title>/, "").replaceAll("currentColor", "#f4f4f5")
		// Paths with no fill of their own (the Zuse bolt) would otherwise draw black.
		.replace("<svg ", '<svg fill="#f4f4f5" ');
	return `data:image/svg+xml;base64,${btoa(markup)}`;
};

/** The site-wide share card at /og.png. */
export async function renderSiteOgPng(): Promise<Uint8Array> {
	const marks = Object.fromEntries(
		Object.entries(SITE_CARD_FILES).map(([name, file]) => [name, svgDataUrl(file)]),
	) as SiteCardMarks;
	return toPng(SiteCard({ marks, icon, glass }), SITE_CARD_SIZE.width, SITE_CARD_SIZE.height);
}

/** Every English post (translations reuse the English images), as template input. */
export async function ogPosts(): Promise<OgPost[]> {
	return (await getPosts()).map((post) => ({
		id: post.id,
		title: post.data.title,
		category: post.data.category,
		date: post.data.date,
		labels: post.data.labels,
	}));
}

export const pngResponse = (png: Uint8Array) =>
	new Response(png as BodyInit, { headers: { "Content-Type": "image/png" } });

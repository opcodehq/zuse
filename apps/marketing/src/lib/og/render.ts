import { initWasm, Resvg } from "@resvg/resvg-wasm";
import resvgWasm from "@resvg/resvg-wasm/index_bg.wasm?module";
import type { ReactNode } from "react";
import satori, { init as initSatori } from "satori/standalone";
import yogaWasm from "satori/yoga.wasm?module";
import { getPosts } from "@/lib/blog";
import { getFeatures } from "@/lib/features";
import icon from "./app-icon.png?inline";
import geistMedium from "./fonts/Geist-Medium.ttf?inline";
import geistRegular from "./fonts/Geist-Regular.ttf?inline";
import geistSemiBold from "./fonts/Geist-SemiBold.ttf?inline";
import { encodeOpaquePng } from "./png";
import { SiteCard } from "./site-card";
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

export const renderOgPng = (post: OgPost, variant: OgVariant = "og") => toPng(OgImage({ post, variant, icon }), OG_SIZES[variant]);

/** The site-wide share card at /og.png. */
export const renderSiteOgPng = () => toPng(SiteCard(), OG_SIZES.og);

async function toPng(element: ReactNode, { width, height }: { width: number; height: number }): Promise<Uint8Array> {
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

/** Every feature or release post, as share-card template input. */
export async function ogFeatures(): Promise<OgPost[]> {
	return (await getFeatures()).map((post) => ({
		id: post.id,
		title: post.data.title,
		category: post.data.category,
		date: post.data.date,
		labels: post.data.labels,
	}));
}

export const pngResponse = (png: Uint8Array) =>
	new Response(png as BodyInit, { headers: { "Content-Type": "image/png" } });

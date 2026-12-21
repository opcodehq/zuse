import { DESKTOP_ICONS, type DesktopIconName } from "@/components/app-demo/desktop-icons";

/**
 * Blog covers: one of the desktop app's own pixel icons, drawn large on a flat
 * brand colour. The icon follows the post's first label (or its category);
 * the colour is picked from the post id so neighbouring cards vary.
 */

export type CoverInput = {
	id: string;
	category: "Guide" | "Note" | "News" | "Feature" | "Release";
	labels?: readonly { name: string }[];
};

export type Cover = { icon: DesktopIconName; background: string; foreground: string; caption: string };

/** Only the app's pixel-art glyphs with a clear silhouette at cover size. */
const LABEL_ICONS: Record<string, DesktopIconName> = {
	Comparison: "search",
	Workflow: "branch",
	"Token maxing": "bolt",
	Architecture: "plug",
	Security: "gear",
	Git: "branch",
	Design: "pen",
	Agents: "chat",
	Remote: "monitor",
	Release: "flag",
	Privacy: "gear",
	Pricing: "bolt",
	Practice: "bookmark",
	Permissions: "gear",
	Performance: "bolt",
	Mobile: "monitor",
	"Local-first": "monitor",
	Harness: "plug",
	Guide: "bookmark",
	"Field notes": "bookmark",
	Cost: "bolt",
	Cloud: "cloud",
	BYOK: "plug",
	Alpha: "flag",
};

const CATEGORY_ICONS: Record<CoverInput["category"], DesktopIconName> = {
	Guide: "bookmark",
	Note: "pen",
	News: "flag",
	Feature: "bolt",
	Release: "flag",
};

/** Flat grounds with the ink that reads on each. */
const SWATCHES = [
	{ background: "#e6f451", foreground: "#10110c" },
	{ background: "#101010", foreground: "#e6f451" },
	{ background: "#e6e3d8", foreground: "#10110c" },
	{ background: "#3b5bfd", foreground: "#f4f6ff" },
	{ background: "#ecefd4", foreground: "#4b4f06" },
] as const;

const hash = (text: string) => {
	let h = 2166136261;
	for (const char of text) h = Math.imul(h ^ char.charCodeAt(0), 16777619) >>> 0;
	return h;
};

export function coverFor(post: CoverInput): Cover {
	const label = post.labels?.find((l) => LABEL_ICONS[l.name]);
	const swatch = SWATCHES[hash(post.id) % SWATCHES.length];
	return {
		icon: label ? LABEL_ICONS[label.name] : CATEGORY_ICONS[post.category],
		...swatch,
		caption: post.labels?.[0]?.name ?? post.category,
	};
}

/** The icon's markup in a given colour, for places that can't inherit currentColor (satori). */
export const coverSvg = (cover: Cover) =>
	DESKTOP_ICONS[cover.icon].replace(/currentColor/g, cover.foreground).replace('width="100%" height="100%" ', "");

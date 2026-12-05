import "./studio.css";
import { getSEO } from "@/lib/seo";
import { DitherEditor } from "@/components/dither/dither-editor";

export const metadata = getSEO({
	absoluteTitle: "Dither studio — Zuse",
	description:
		"Create a dithered wallpaper with local image processing, color palettes, and PNG export. Free, private, and entirely in your browser.",
	path: "/tools/dither",
});

export default function DitherPage() {
	return <DitherEditor />;
}

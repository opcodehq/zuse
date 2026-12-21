import type { CSSProperties, ReactNode } from "react";
import { coverFor, coverSvg } from "@/lib/covers";

/**
 * The Journal share card (og.png, 1200×630), in the same look as the post's
 * cover: its flat colour and pixel icon, with the title, the category and the
 * date. Rendered with satori, so only flexbox.
 */

export type OgCategory = "Guide" | "Note" | "News" | "Feature" | "Release";

export interface OgPost {
	id: string;
	title: string;
	category: OgCategory;
	date: Date;
	labels?: readonly { name: string }[];
}

export type OgVariant = "og";

export const OG_SIZES = { og: { width: 1200, height: 630 } } as const;


const CATEGORY_LABELS: Record<OgCategory, string> = {
	Guide: "Guide",
	Note: "Engineering note",
	News: "News",
	Feature: "Feature",
	Release: "Release",
};

/** Long titles step down so every title fits in three lines or fewer. */
export const ogTitleSize = (title: string) =>
	title.length <= 40 ? 68 : title.length <= 60 ? 60 : title.length <= 80 ? 52 : 46;

const formatDate = (date: Date) =>
	date.toLocaleDateString("en", { year: "numeric", month: "long", day: "numeric", timeZone: "UTC" });

/** The element satori renders for a post. `icon` is the Zuse app icon as a data URL. */
export function OgImage({ post, icon }: { post: OgPost; variant?: OgVariant; icon: string }): ReactNode {
	const { width, height } = OG_SIZES.og;
	const size = ogTitleSize(post.title);
	const cover = coverFor(post);
	const art = `data:image/svg+xml;base64,${btoa(coverSvg(cover))}`;
	const fg = cover.foreground;
	const root: CSSProperties = {
		width,
		height,
		display: "flex",
		position: "relative",
		background: cover.background,
		fontFamily: "Geist",
		color: fg,
	};
	return (
		<div style={root}>
			<img src={art} width={300} height={300} style={{ position: "absolute", right: 72, top: 165, opacity: 0.95 }} alt="" />
			<div style={{ display: "flex", flexDirection: "column", justifyContent: "space-between", padding: "60px 72px", width: 760 }}>
				<div style={{ display: "flex", alignItems: "center", gap: 14 }}>
					<img src={icon} width={40} height={40} style={{ borderRadius: 10 }} alt="" />
					<span style={{ fontSize: 30, fontWeight: 600, letterSpacing: -0.6 }}>Zuse</span>
				</div>
				<div style={{ display: "flex", fontSize: size, fontWeight: 500, lineHeight: 1.06, letterSpacing: -size * 0.035 }}>
					{post.title}
				</div>
				<div style={{ display: "flex", gap: 12, fontSize: 24, opacity: 0.75 }}>
					<span>{CATEGORY_LABELS[post.category]}</span>
					<span>·</span>
					<span>{formatDate(post.date)}</span>
				</div>
			</div>
		</div>
	);
}

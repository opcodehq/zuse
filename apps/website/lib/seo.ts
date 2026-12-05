import type { Metadata } from "next";
import { languageAlternates } from "./localized-pages";

const APEX_HOST = "zuse.sh";
const CANONICAL_ORIGIN = "https://www.zuse.sh";

/**
 * The marketing site is served at www.zuse.sh; the apex host 308s there.
 * Normalize a misconfigured apex env so canonicals, sitemap, and robots
 * stay on the host that actually serves the page. Leave other hosts alone
 * so preview deployments can still set NEXT_PUBLIC_SITE_URL.
 */
export function resolveSiteUrl(
	raw = process.env.NEXT_PUBLIC_SITE_URL ?? CANONICAL_ORIGIN,
): string {
	try {
		const url = new URL(raw);
		if (url.hostname === APEX_HOST) {
			url.hostname = `www.${APEX_HOST}`;
		}
		url.protocol = "https:";
		url.pathname = "/";
		url.search = "";
		url.hash = "";
		return url.origin;
	} catch {
		return CANONICAL_ORIGIN;
	}
}

export const siteConfig = {
	name: "Zuse",
	description:
		"Run open source cloud agents with Zuse. Work locally or in isolated cloud workspaces, use your existing model subscriptions, and review every change.",

	url: resolveSiteUrl(),
	ogImage: "/og.png",
	icon: "/app-icon.png",
	twitter: "@zuse_sh",
};

/** Keep search snippets concise without changing the visible page copy. */
export function metaDescription(value: string): string {
	const text = value.replace(/\s+/g, " ").trim();
	const characters = Array.from(text);
	if (characters.length <= 160) return text;
	const prefix = characters.slice(0, 159).join("");
	const boundary = prefix.lastIndexOf(" ");
	return `${(boundary >= 100 ? prefix.slice(0, boundary) : prefix).replace(/[\s,;:—-]+$/, "")}…`;
}

export interface GetSEOOptions {
	/** Page specific title. Rendered as `${title} | ${siteName}`. Omit for the site default. */
	title?: string;
	/** Full title used verbatim, without the `| ${siteName}` suffix. Wins over `title`. */
	absoluteTitle?: string;
	description?: string;
	/** Path of the page, e.g. "/blog". Used for the canonical URL and og:url. */
	path?: string;
	/** Absolute or root relative OG / Twitter image. */
	image?: string;
	keywords?: string[];
	/** Set to true to keep the page out of search engines. */
	noIndex?: boolean;
	/**
	 * English path this page translates, when it is a translated page. Sets
	 * hreflang to every shipped version of that path. Defaults to `path`.
	 */
	alternatesOf?: string;
	/**
	 * Absolute URL of the canonical version when it lives somewhere other than
	 * `path`, such as a docs page this post mirrors. Sets the canonical link and
	 * og:url to it and drops the language alternates, since hreflang belongs on
	 * the canonical page.
	 */
	canonical?: string;
}

/**
 * Builds a complete Next.js `Metadata` object (title, description, canonical,
 * Open Graph, Twitter, robots, etc.) from a few page level inputs so every page
 * exposes consistent, SEO ready metadata.
 */
export function getSEO({
	title,
	absoluteTitle,
	description = siteConfig.description,
	path = "/",
	image = siteConfig.ogImage,
	keywords,
	noIndex = false,
	alternatesOf = path,
	canonical,
}: GetSEOOptions = {}): Metadata {
	description = metaDescription(description);
	const resolvedTitle =
		absoluteTitle ??
		(title ? `${title} | ${siteConfig.name}` : siteConfig.name);
	const url = new URL(canonical ?? path, siteConfig.url).toString();

	return {
		metadataBase: new URL(siteConfig.url),
		title: resolvedTitle,
		description,
		applicationName: siteConfig.name,
		category: "Developer Tools",
		manifest: "/manifest.webmanifest",
		icons: {
			icon: siteConfig.icon,
			shortcut: siteConfig.icon,
			apple: siteConfig.icon,
		},
		keywords,
		authors: [{ name: siteConfig.name, url: siteConfig.url }],
		creator: siteConfig.name,
		publisher: siteConfig.name,
		alternates: {
			canonical: url,
			...(canonical
				? {}
				: { languages: languageAlternates(alternatesOf, siteConfig.url) }),
		},
		openGraph: {
			type: "website",
			siteName: siteConfig.name,
			title: resolvedTitle,
			description,
			url,
			locale: "en_US",
			images: [
				{
					url: image,
					width: 1200,
					height: 630,
					alt: resolvedTitle,
				},
			],
		},
		twitter: {
			card: "summary_large_image",
			title: resolvedTitle,
			description,
			images: [image],
			creator: siteConfig.twitter,
		},
		robots: noIndex
			? { index: false, follow: false }
			: {
					index: true,
					follow: true,
					googleBot: {
						index: true,
						follow: true,
						"max-image-preview": "large",
						"max-snippet": -1,
						"max-video-preview": -1,
					},
				},
	};
}

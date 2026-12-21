import { languageAlternates } from "./localized-pages";

const APEX_HOST = "zuse.sh";
const CANONICAL_ORIGIN = "https://www.zuse.sh";

/**
 * The marketing site is served at www.zuse.sh; the apex host 308s there.
 * Normalize a misconfigured apex value so canonicals, the sitemap and robots
 * stay on the host that serves the page. Other hosts are left alone so a
 * preview deployment can set its own origin.
 */
export function resolveSiteUrl(raw: string = import.meta.env.NEXT_PUBLIC_SITE_URL ?? CANONICAL_ORIGIN): string {
	try {
		const url = new URL(raw);
		if (url.hostname === APEX_HOST) url.hostname = `www.${APEX_HOST}`;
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
		"Open source AI interns for your engineering team. Assign tickets in Slack, Linear or GitHub, share team memory across Interns, and review every pull request.",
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

export interface SEOOptions {
	/** Rendered as `${title} | Zuse`. Omit for the site default. */
	title?: string;
	/** Full title used verbatim. Wins over `title`. */
	absoluteTitle?: string;
	description?: string;
	/** Path of the page, e.g. "/blog". Used for the canonical URL and og:url. */
	path?: string;
	/** Absolute or root-relative OG and Twitter image. */
	image?: string;
	keywords?: string[];
	noIndex?: boolean;
	/** English path this page translates; sets hreflang to every shipped version. Defaults to `path`. */
	alternatesOf?: string;
	/** Absolute canonical URL when it lives elsewhere; drops hreflang. */
	canonical?: string;
	/** og:locale, e.g. "zh_CN". */
	ogLocale?: string;
	ogAlternateLocales?: string[];
	ogType?: "website" | "article";
	article?: { publishedTime: string; modifiedTime: string; authors: string[] };
}

export interface SEO {
	title: string;
	description: string;
	canonical: string;
	alternates: { hreflang: string; href: string }[];
	image: string;
	keywords?: string[];
	noIndex: boolean;
	ogLocale: string;
	ogAlternateLocales: string[];
	ogType: "website" | "article";
	article?: SEOOptions["article"];
}

/** The same metadata the Next.js site produced with getSEO, as plain values for <head>. */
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
	ogLocale = "en_US",
	ogAlternateLocales = [],
	ogType = "website",
	article,
}: SEOOptions = {}): SEO {
	const resolvedTitle = absoluteTitle ?? (title ? `${title} | ${siteConfig.name}` : siteConfig.name);
	// The origin is written without a trailing slash, as the previous site did.
	const absolute = (value: string) => new URL(value, siteConfig.url).toString().replace(/^(https?:\/\/[^/]+)\/$/, "$1");
	return {
		title: resolvedTitle,
		description: metaDescription(description),
		canonical: absolute(canonical ?? path),
		alternates: canonical
			? []
			: Object.entries(languageAlternates(alternatesOf, siteConfig.url)).map(([hreflang, href]) => ({
					hreflang,
					href: absolute(href),
				})),
		image: new URL(image, siteConfig.url).toString(),
		keywords,
		noIndex,
		ogLocale,
		ogAlternateLocales,
		ogType,
		article,
	};
}

/** Serialize JSON-LD with opening tags escaped so the payload cannot close the script. */
export const jsonLd = (data: unknown) => JSON.stringify(data).replaceAll("<", "\\u003c");

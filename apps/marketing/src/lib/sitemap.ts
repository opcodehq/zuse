import { CHECKED_ON } from "@/lib/cloud-agents";
import { LEGAL_PAGES } from "@/lib/legal";
import {
	languageAlternates,
	localesFor,
	localizedPath,
} from "@/lib/localized-pages";
import { ALL_PAGE_PATHS } from "@/lib/pages";
import { siteConfig } from "@/lib/seo";

export interface SitemapEntry {
	url: string;
	lastModified?: Date;
	/** hreflang -> absolute URL, including x-default. */
	languages?: Record<string, string>;
}

export interface SitemapPost {
	id: string;
	data: { date: Date; updated?: Date; canonicalUrl?: string };
}

export interface SitemapRelease {
	version: string;
	date: string | null;
}

const url = (path: string) => new URL(path, siteConfig.url).toString();

/** lastmod only when we have a real content date; never invent one. */
function dated(
	path: string,
	lastModified?: Date | string | null,
): SitemapEntry {
	const entry: SitemapEntry = { url: url(path) };
	if (lastModified != null && lastModified !== "")
		entry.lastModified = new Date(lastModified);
	return entry;
}

/**
 * One entry per shipped language version of an English `path`, each listing
 * every version (and the English x-default) as alternates. Paths with no
 * translation get a single plain entry.
 */
function localized(
	path: string,
	lastModified?: Date | string | null,
): SitemapEntry[] {
	const locales = localesFor(path);
	if (locales.length === 1) return [dated(path, lastModified)];
	const languages = languageAlternates(path, siteConfig.url);
	return locales.map((locale) => ({
		...dated(localizedPath(path, locale), lastModified),
		languages,
	}));
}

/** Every canonical URL on the site, in the order the previous site listed them. */
export function sitemapEntries(
	posts: readonly SitemapPost[],
	releases: readonly SitemapRelease[],
	features: readonly SitemapPost[] = [],
): SitemapEntry[] {
	return [
		...localized("/"),
		...[
			"/tools",
			"/tools/git-worktree-generator",
			"/tools/git-worktree-cleanup",
			"/tools/agent-handoff-prompt",
			"/tools/agents-md-generator",
			"/tools/mcp-config-converter",
			"/tools/coding-agent-cost-calculator",
			"/tools/dither",
			"/demo/guided-review",
			"/teams",
			"/teams/faq",
		].map(
			(path) => ({ url: url(path) }),
		),
		...localized("/developers"),
		dated("/changelog", releases[0]?.date),
		...localized("/pricing"),
		...ALL_PAGE_PATHS.flatMap((path) => localized(path)),
		{ url: url("/blog") },
		...(features.length ? [{ url: url("/features") }] : []),
		...localized("/cloud-coding-agents", CHECKED_ON),
		...features
			.filter((post) => !post.data.canonicalUrl)
			.toSorted((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
			.flatMap((post) =>
				localized(`/features/${post.id}`, post.data.updated ?? post.data.date),
			),
		...posts
			// A post whose canonical lives elsewhere is not a canonical URL.
			.filter((post) => !post.data.canonicalUrl)
			.toSorted((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
			.flatMap((post) =>
				localized(`/blog/${post.id}`, post.data.updated ?? post.data.date),
			),
		...releases.map((release) =>
			dated(`/changelog/${encodeURIComponent(release.version)}`, release.date),
		),
		...LEGAL_PAGES.map(({ slug }) => ({ url: url(`/${slug}`) })),
	];
}

export const escapeXml = (value: string) =>
	value
		.replace(/&/g, "&amp;")
		.replace(/'/g, "&apos;")
		.replace(/"/g, "&quot;")
		.replace(/</g, "&lt;")
		.replace(/>/g, "&gt;");

/** The XML the previous site's generator wrote, byte for byte. */
export function sitemapXml(entries: readonly SitemapEntry[]): string {
	const hasAlternates = entries.some((entry) => entry.languages);
	let xml =
		'<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9"';
	xml += hasAlternates
		? ' xmlns:xhtml="http://www.w3.org/1999/xhtml">\n'
		: ">\n";
	for (const entry of entries) {
		xml += `<url>\n<loc>${escapeXml(entry.url)}</loc>\n`;
		for (const [hreflang, href] of Object.entries(entry.languages ?? {})) {
			xml += `<xhtml:link rel="alternate" hreflang="${hreflang}" href="${escapeXml(href)}" />\n`;
		}
		if (entry.lastModified)
			xml += `<lastmod>${entry.lastModified.toISOString()}</lastmod>\n`;
		xml += "</url>\n";
	}
	return `${xml}</urlset>\n`;
}

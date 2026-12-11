import type { MetadataRoute } from "next";
import changelogData from "@/content/changelog.json";
import type { ChangeRelease } from "@/lib/changelog-arcade";
import { CHECKED_ON } from "@/lib/cloud-agents";
import { LEGAL_PAGES } from "@/lib/legal-pages";
import {
	languageAlternates,
	localesFor,
	localizedPath,
} from "@/lib/localized-pages";
import { siteConfig } from "@/lib/seo";
import { blog } from "@/lib/source";

export const dynamic = "force-static";

const url = (path: string) => new URL(path, siteConfig.url).toString();

/** lastmod only when we have a real content date; never invent one. */
function dated(path: string, lastModified: Date | string | null | undefined) {
	const entry: MetadataRoute.Sitemap[number] = { url: url(path) };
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
): MetadataRoute.Sitemap {
	const locales = localesFor(path);
	if (locales.length === 1) return [dated(path, lastModified)];
	const languages = languageAlternates(path, siteConfig.url);
	return locales.map((locale) => ({
		...dated(localizedPath(path, locale), lastModified),
		alternates: { languages },
	}));
}

export default function sitemap(): MetadataRoute.Sitemap {
	const releases = changelogData as ChangeRelease[];
	return [
		...localized("/"),
		...[
			"/tools/dither",
			"/demo/guided-review",
			"/developers",
			"/teams",
			"/teams/faq",
		].map((path) => ({
			url: url(path),
		})),
		dated("/changelog", releases[0]?.date),
		...localized("/pricing"),
		{ url: url("/blog") },
		...localized("/cloud-coding-agents", CHECKED_ON),
		...blog
			.getPages()
			// A post whose canonical lives elsewhere is not a canonical URL.
			.filter((page) => !page.data.canonicalUrl)
			.flatMap((page) =>
				localized(page.url, page.data.updated ?? page.data.date),
			),
		...releases.map((release) =>
			dated(`/changelog/${encodeURIComponent(release.version)}`, release.date),
		),
		...LEGAL_PAGES.map(({ path }) => ({ url: url(path) })),
	];
}

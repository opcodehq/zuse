import { websiteLocales, websitePath } from "@zuse/i18n/registry";
import type { MetadataRoute } from "next";
import changelogData from "@/content/changelog.json";
import { type ChangeRelease } from "@/lib/changelog-arcade";
import { CHECKED_ON } from "@/lib/cloud-agents";
import { LEGAL_PAGES } from "@/lib/legal-pages";
import { siteConfig } from "@/lib/seo";
import { blog } from "@/lib/source";
import { websiteAlternates } from "@/lib/website-localization";

const url = (path: string) => new URL(path, siteConfig.url).toString();

/** lastmod only when we have a real content date; never invent one. */
function dated(path: string, lastModified: Date | string | null | undefined) {
	const entry: MetadataRoute.Sitemap[number] = { url: url(path) };
	if (lastModified != null && lastModified !== "") entry.lastModified = new Date(lastModified);
	return entry;
}

export default function sitemap(): MetadataRoute.Sitemap {
	const releases = changelogData as ChangeRelease[];
	return [
		...websiteLocales.map((locale) => ({
			url: url(websitePath(locale)),
			alternates: { languages: websiteAlternates() },
		})),
		...["/tools/dither", "/demo/guided-review", "/developers"].map((path) => ({
			url: url(path),
		})),
		dated("/changelog", releases[0]?.date),
		dated("/pricing", undefined),
		{ url: url("/blog") },
		dated("/cloud-coding-agents", CHECKED_ON),
		...blog.getPages().map((page) =>
			dated(page.url, page.data.updated ?? page.data.date),
		),
		...releases.map((release) =>
			dated(`/changelog/${encodeURIComponent(release.version)}`, release.date),
		),
		...LEGAL_PAGES.map(({ path }) => ({ url: url(path) })),
	];
}

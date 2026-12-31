import { afterAll, describe, expect, it, vi } from "vitest";

// Runs before the static imports: `siteConfig.url` is read when `@/lib/seo` loads,
// so a preview NEXT_PUBLIC_SITE_URL in the shell would otherwise leak in.
const originalSiteUrl = vi.hoisted(() => {
	const value = process.env.NEXT_PUBLIC_SITE_URL;
	delete process.env.NEXT_PUBLIC_SITE_URL;
	return value;
});

import { getReleases } from "./changelog";
import { LEGAL_PAGES } from "./legal";
import { sitemapEntries, sitemapXml } from "./sitemap";
import { readBlogPosts } from "./test-support/blog-posts";

afterAll(() => {
	if (originalSiteUrl === undefined) delete process.env.NEXT_PUBLIC_SITE_URL;
	else process.env.NEXT_PUBLIC_SITE_URL = originalSiteUrl;
});

const posts = [
	{ id: "first-article", data: { date: new Date("2026-09-01") } },
	{ id: "new-article", data: { date: new Date("2026-09-01"), updated: new Date("2026-09-24") } },
	{
		id: "mirrored-guide",
		data: { date: new Date("2026-09-01"), canonicalUrl: "https://docs.zuse.sh/how-to/mirrored-guide" },
	},
	{ id: "conductor-alternative", data: { date: new Date("2026-12-03") } },
];
const releases = [
	{ version: "0.27.17", date: "2026-12-06" },
	{ version: "0.26.0-preview.5", date: "2026-11-11" },
	{ version: "0.1.0+build", date: null },
];
const entries = sitemapEntries(posts, releases);
const paths = entries.map((entry) => new URL(entry.url).pathname);
const byPath = (path: string) => entries.find((entry) => new URL(entry.url).pathname === path);

describe("public sitemap", () => {
	it("discovers articles and includes pricing, the directory, developer pages and the guided review demo", () => {
		expect(paths).toEqual(
			expect.arrayContaining([
				"/",
				"/blog",
				"/pricing",
				"/cloud-coding-agents",
				"/developers",
				"/tools",
				"/tools/git-worktree-generator",
				"/tools/git-worktree-cleanup",
				"/tools/agent-handoff-prompt",
				"/tools/agents-md-generator",
				"/tools/mcp-config-converter",
				"/tools/coding-agent-cost-calculator",
				"/tools/dither",
				"/demo/guided-review",
				"/changelog",
				"/blog/first-article",
				"/blog/new-article",
			]),
		);
		expect(new Set(paths).size).toBe(paths.length);
	});

	it("includes every public legal and trust page", () => {
		expect(paths).toEqual(expect.arrayContaining(LEGAL_PAGES.map((page) => `/${page.slug}`)));
	});

	it("leaves out posts whose canonical page lives elsewhere", () => {
		expect(paths).not.toContain("/blog/mirrored-guide");
		expect(paths).toContain("/blog/new-article");
	});

	it("uses real content dates and never manufactures one", () => {
		expect(byPath("/blog/first-article")?.lastModified).toEqual(new Date("2026-09-01"));
		expect(byPath("/blog/new-article")?.lastModified).toEqual(new Date("2026-09-24"));
		expect(byPath("/cloud-coding-agents")?.lastModified).toEqual(new Date("2026-12-02"));
		expect(byPath("/changelog")?.lastModified).toEqual(new Date("2026-12-06"));
		expect(byPath("/pricing")?.lastModified).toBeUndefined();
		expect(byPath("/blog")?.lastModified).toBeUndefined();
	});

	it("encodes changelog versions in their URLs", () => {
		expect(paths).toContain("/changelog/0.26.0-preview.5");
		expect(paths).toContain("/changelog/0.1.0%2Bbuild");
		expect(byPath("/changelog/0.1.0%2Bbuild")?.lastModified).toBeUndefined();
	});

	it("lists every translation with hreflang alternates and an English x-default", () => {
		for (const path of ["/blog/conductor-alternative", "/zh-Hans/blog/conductor-alternative", "/zh-Hant/blog/conductor-alternative"]) {
			expect(byPath(path)?.languages).toEqual({
				en: "https://www.zuse.sh/blog/conductor-alternative",
				"zh-Hans": "https://www.zuse.sh/zh-Hans/blog/conductor-alternative",
				"zh-Hant": "https://www.zuse.sh/zh-Hant/blog/conductor-alternative",
				"x-default": "https://www.zuse.sh/blog/conductor-alternative",
			});
			expect(byPath(path)?.lastModified).toEqual(new Date("2026-12-03"));
		}
		expect(Object.keys(byPath("/fr")?.languages ?? {})).toEqual(["en", "fr", "de", "zh-Hans", "zh-Hant", "ja", "ko", "x-default"]);
		expect(byPath("/blog/first-article")?.languages).toBeUndefined();
	});

	it("lists every URL on the canonical www host", () => {
		for (const entry of entries) expect(entry.url.startsWith("https://www.zuse.sh/")).toBe(true);
	});

	it("serializes the XML format search engines already read", () => {
		const xml = sitemapXml(sitemapEntries(posts.slice(0, 2), releases.slice(0, 1)));
		expect(xml.startsWith('<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" xmlns:xhtml="http://www.w3.org/1999/xhtml">\n<url>\n<loc>https://www.zuse.sh/</loc>\n<xhtml:link rel="alternate" hreflang="en" href="https://www.zuse.sh/" />\n')).toBe(true);
		expect(xml).toContain("<url>\n<loc>https://www.zuse.sh/blog/new-article</loc>\n<lastmod>2026-09-24T00:00:00.000Z</lastmod>\n</url>\n");
		expect(xml.endsWith("<loc>https://www.zuse.sh/accessibility</loc>\n</url>\n</urlset>\n")).toBe(true);
		expect(sitemapXml([{ url: "https://www.zuse.sh/?a=1&b=2" }])).toContain("<loc>https://www.zuse.sh/?a=1&amp;b=2</loc>");
	});

	it("covers the real Journal and changelog", () => {
		const real = sitemapEntries(readBlogPosts(), getReleases());
		const realPaths = real.map((entry) => new URL(entry.url).pathname);
		expect(realPaths).not.toContain("/blog/resume-coding-agent-session-with-another-provider");
		expect(realPaths).toContain("/zh-Hant/blog/t3-code-alternative");
		expect(new Set(realPaths).size).toBe(realPaths.length);
	});
});

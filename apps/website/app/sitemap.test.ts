import { afterAll, describe, expect, it, vi } from "vitest";

vi.mock("@/lib/source", () => ({
	blog: {
		getPages: () => [
			{ url: "/blog/first-article", data: {} },
			{ url: "/blog/new-article", data: { updated: new Date("2026-09-24") } },
			{
				url: "/blog/mirrored-guide",
				data: { canonicalUrl: "https://docs.zuse.sh/how-to/mirrored-guide" },
			},
		],
	},
}));

import sitemap from "./sitemap";

// Runs before the static imports: `siteConfig.url` is read when `@/lib/seo` loads,
// so a preview NEXT_PUBLIC_SITE_URL in the shell would otherwise leak in.
const originalSiteUrl = vi.hoisted(() => {
	const value = process.env.NEXT_PUBLIC_SITE_URL;
	delete process.env.NEXT_PUBLIC_SITE_URL;
	return value;
});

afterAll(() => {
	if (originalSiteUrl === undefined) delete process.env.NEXT_PUBLIC_SITE_URL;
	else process.env.NEXT_PUBLIC_SITE_URL = originalSiteUrl;
});

describe("public sitemap", () => {
	it("discovers articles from the content collection and includes pricing, the directory, and the guided review demo", () => {
		const paths = sitemap().map((entry) => new URL(entry.url).pathname);
		expect(paths).toEqual(
			expect.arrayContaining([
				"/blog",
				"/pricing",
				"/cloud-coding-agents",
				"/demo/guided-review",
				"/blog/first-article",
				"/blog/new-article",
			]),
		);
		expect(new Set(paths).size).toBe(paths.length);
	});

	it("leaves out posts whose canonical page lives elsewhere", () => {
		const paths = sitemap().map((entry) => new URL(entry.url).pathname);
		expect(paths).not.toContain("/blog/mirrored-guide");
		expect(paths).toContain("/blog/new-article");
	});

	it("does not manufacture modification dates for published content", () => {
		const entries = sitemap();
		const blogDates = Object.fromEntries(
			entries
				.filter((entry) => new URL(entry.url).pathname.startsWith("/blog/"))
				.map((entry) => [new URL(entry.url).pathname, entry.lastModified]),
		);
		expect(blogDates["/blog/first-article"]).toBeUndefined();
		expect(blogDates["/blog/new-article"]).toEqual(new Date("2026-09-24"));
		const directory = entries.find((entry) =>
			entry.url.endsWith("/cloud-coding-agents"),
		);
		expect(directory?.lastModified).toEqual(new Date("2026-12-02"));
	});

	it("lists every URL on the canonical www host", () => {
		for (const entry of sitemap()) {
			expect(entry.url.startsWith("https://www.zuse.sh")).toBe(true);
		}
	});
});

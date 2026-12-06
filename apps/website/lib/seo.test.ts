import { afterAll, describe, expect, it, vi } from "vitest";
import robots from "../app/robots";
import { getSEO, metaDescription, resolveSiteUrl, siteConfig } from "./seo";

// Runs before the static imports: `siteConfig.url` is read when `./seo` loads,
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

describe("resolveSiteUrl", () => {
	it("defaults and normalizes the apex host to www", () => {
		expect(resolveSiteUrl()).toBe("https://www.zuse.sh");
		expect(resolveSiteUrl("https://zuse.sh")).toBe("https://www.zuse.sh");
		expect(resolveSiteUrl("http://zuse.sh/")).toBe("https://www.zuse.sh");
		expect(resolveSiteUrl("https://zuse.sh/blog")).toBe("https://www.zuse.sh");
	});

	it("leaves non-apex hosts unchanged so preview URLs still work", () => {
		expect(resolveSiteUrl("https://web-git-abc.vercel.app")).toBe(
			"https://web-git-abc.vercel.app",
		);
	});

	it("falls back when the value is not a URL", () => {
		expect(resolveSiteUrl("not a url")).toBe("https://www.zuse.sh");
	});
});

describe("site metadata", () => {
	it("uses the www origin for the live site", () => {
		expect(siteConfig.url).toBe("https://www.zuse.sh");
	});

	it("emits a per-page canonical and og:url on the www host", () => {
		const home = getSEO({
			absoluteTitle: "Open Source Cloud Agents for Coding | Zuse",
			path: "/",
		});
		expect(home.alternates?.canonical).toBe("https://www.zuse.sh/");
		expect(home.openGraph?.url).toBe("https://www.zuse.sh/");

		const post = getSEO({
			title: "Choose where your agents run",
			path: "/blog/choose-where-agents-run",
		});
		expect(post.alternates?.canonical).toBe(
			"https://www.zuse.sh/blog/choose-where-agents-run",
		);
		expect(post.title).toBe("Choose where your agents run | Zuse");
	});

	it("points canonical and og:url at an external canonical page and drops hreflang", () => {
		const mirrored = getSEO({
			title: "Resume with another provider",
			path: "/blog/resume-coding-agent-session-with-another-provider",
			canonical: "https://docs.zuse.sh/how-to/resume-with-another-provider",
		});
		expect(mirrored.alternates?.canonical).toBe(
			"https://docs.zuse.sh/how-to/resume-with-another-provider",
		);
		expect(mirrored.openGraph?.url).toBe(
			"https://docs.zuse.sh/how-to/resume-with-another-provider",
		);
		expect(mirrored.alternates?.languages).toBeUndefined();
	});

	it("points robots.txt at the canonical host and sitemap", () => {
		const manifest = robots();
		expect(manifest.host).toBe("https://www.zuse.sh");
		expect(manifest.sitemap).toBe("https://www.zuse.sh/sitemap.xml");
	});
});


describe("search descriptions", () => {
	it("preserves concise copy and normalizes whitespace", () => {
		expect(metaDescription(" A clear\n description. ")).toBe("A clear description.");
	});

	it("bounds long descriptions consistently across search and social tags", () => {
		const description = "A practical guide to running and reviewing cloud coding agents. ".repeat(5);
		const seo = getSEO({ description });
		expect(Array.from(seo.description ?? "").length).toBeLessThanOrEqual(160);
		expect(seo.description).toMatch(/…$/);
		expect(seo.openGraph?.description).toBe(seo.description);
		expect(seo.twitter?.description).toBe(seo.description);
	});

	it("does not split Unicode characters when shortening unspaced text", () => {
		expect(metaDescription("界".repeat(170))).toBe(`${"界".repeat(159)}…`);
	});
});

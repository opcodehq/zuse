import { websiteLocales } from "@zuse/i18n/registry";
import { describe, expect, it } from "vitest";
import {
	languageAlternates,
	localesFor,
	localizedHref,
	localizedPath,
	splitLocalizedPath,
} from "./localized-pages";
import { getSEO } from "./seo";

const origin = "https://www.zuse.sh";

describe("localized pages", () => {
	it("ships the homepage in every website locale, English first", () => {
		expect(localesFor("/")).toEqual(websiteLocales);
		expect(localesFor("/no-such-page")).toEqual(["en"]);
	});

	it("builds locale paths and splits them back", () => {
		expect(localizedPath("/", "en")).toBe("/");
		expect(localizedPath("/", "zh-Hans")).toBe("/zh-Hans");
		expect(localizedPath("/pricing", "zh-Hant")).toBe("/zh-Hant/pricing");
		expect(splitLocalizedPath("/zh-Hans/pricing")).toEqual({
			locale: "zh-Hans",
			path: "/pricing",
		});
		expect(splitLocalizedPath("/ko")).toEqual({ locale: "ko", path: "/" });
		expect(splitLocalizedPath("/pricing")).toEqual({
			locale: "en",
			path: "/pricing",
		});
		expect(splitLocalizedPath("/en/pricing").locale).toBe("en");
	});

	it("links to a translation only when it exists", () => {
		expect(localizedHref("/#workflow", "ko")).toBe("/ko#workflow");
		expect(localizedHref("/#workflow", "en")).toBe("/#workflow");
		expect(localizedHref("/no-such-page", "ja")).toBe("/no-such-page");
		expect(localizedHref("https://docs.zuse.sh/start", "ja")).toBe(
			"https://docs.zuse.sh/start",
		);
	});

	it("gives every page an English x-default", () => {
		const home = languageAlternates("/", origin);
		expect(Object.keys(home)).toEqual([...websiteLocales, "x-default"]);
		expect(home["x-default"]).toBe(home.en);
		expect(languageAlternates("/no-such-page", origin)).toEqual({
			en: `${origin}/no-such-page`,
			"x-default": `${origin}/no-such-page`,
		});
	});

	it("emits language-only hreflang on English pages, not en-US", () => {
		const languages = getSEO({ path: "/changelog" }).alternates?.languages;
		expect(languages).toEqual({
			en: `${origin}/changelog`,
			"x-default": `${origin}/changelog`,
		});
	});
});

describe("Chinese Journal translations", () => {
	it("registers exactly the posts that exist in both Chinese folders", async () => {
		const { readdirSync, existsSync } = await import("node:fs");
		const { join } = await import("node:path");
		const { CHINESE_BLOG_SLUGS } = await import("./localized-pages");
		const root = join(process.cwd(), "content");
		for (const locale of ["zh-Hans", "zh-Hant"]) {
			const slugs = readdirSync(join(root, `blog-${locale}`))
				.filter((f) => f.endsWith(".mdx"))
				.map((f) => f.replace(/\.mdx$/, ""))
				.sort();
			expect(slugs).toEqual([...CHINESE_BLOG_SLUGS].sort());
		}
		for (const slug of CHINESE_BLOG_SLUGS)
			expect(existsSync(join(root, "blog", `${slug}.mdx`))).toBe(true);
	});

	it("keeps every price and machine-minute figure from the English pricing copy", async () => {
		const { PRICING_COPY } = await import("./copy/pricing");
		const figures = (text: string) =>
			(text.match(/\$\d+(?:\.\d+)?|\d{1,3}(?:,\d{3})+|\d+ vCPU \/ \d+ GB/g) ?? []).sort();
		const all = (copy: (typeof PRICING_COPY)["en"]) =>
			figures(
				JSON.stringify([copy.plans, copy.costs, copy.comparison, copy.minuteNote]),
			);
		expect(all(PRICING_COPY["zh-Hans"])).toEqual(all(PRICING_COPY.en));
		expect(all(PRICING_COPY["zh-Hant"])).toEqual(all(PRICING_COPY.en));
	});

	it("links translated pages in both directions", async () => {
		const { languageAlternates } = await import("./localized-pages");
		expect(
			languageAlternates("/blog/t3-code-alternative", "https://www.zuse.sh"),
		).toEqual({
			en: "https://www.zuse.sh/blog/t3-code-alternative",
			"zh-Hans": "https://www.zuse.sh/zh-Hans/blog/t3-code-alternative",
			"zh-Hant": "https://www.zuse.sh/zh-Hant/blog/t3-code-alternative",
			"x-default": "https://www.zuse.sh/blog/t3-code-alternative",
		});
		expect(Object.keys(languageAlternates("/pricing", "https://x.dev"))).toEqual([
			"en",
			"zh-Hans",
			"zh-Hant",
			"x-default",
		]);
	});
});

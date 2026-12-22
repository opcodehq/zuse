import { describe, expect, it } from "vitest";
import { cleanPathname, languageSwitchHref, localesFor, localizedHref, splitLocalizedPath } from "./localized-pages";

describe("localized pages", () => {
	it("turns static build URLs into the page path", () => {
		expect(cleanPathname("/de/product/cloud.html")).toBe("/de/product/cloud");
		expect(cleanPathname("/fr.html")).toBe("/fr");
		expect(cleanPathname("/index.html")).toBe("/");
		expect(cleanPathname("/pricing")).toBe("/pricing");
		expect(splitLocalizedPath(cleanPathname("/zh-Hans/pricing.html"))).toEqual({ locale: "zh-Hans", path: "/pricing" });
	});

	it("ships every product and use-case page in every locale", () => {
		expect(localesFor("/product/cloud")).toEqual(["en", "fr", "de", "zh-Hans", "zh-Hant", "ja", "ko"]);
		expect(localizedHref("/use-cases/bug-fixing#faq", "ja")).toBe("/ja/use-cases/bug-fixing#faq");
		expect(localizedHref("/blog/clean-up-agent-worktrees", "fr")).toBe("/blog/clean-up-agent-worktrees");
	});

	it("switches to the translated page when available or that locale's home otherwise", () => {
		expect(languageSwitchHref("/pricing", "ja")).toBe("/ja/pricing");
		expect(languageSwitchHref("/blog/t3-code-alternative", "zh-Hans")).toBe("/zh-Hans/blog/t3-code-alternative");
		expect(languageSwitchHref("/blog/t3-code-alternative", "fr")).toBe("/fr");
		expect(languageSwitchHref("/blog", "de")).toBe("/de");
		expect(languageSwitchHref("/blog", "en")).toBe("/blog");
	});
});

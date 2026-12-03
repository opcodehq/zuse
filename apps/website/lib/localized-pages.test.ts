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
		const languages = getSEO({ path: "/pricing" }).alternates?.languages;
		expect(languages).toEqual({
			en: `${origin}/pricing`,
			"x-default": `${origin}/pricing`,
		});
	});
});

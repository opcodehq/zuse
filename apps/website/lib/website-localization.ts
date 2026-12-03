import type { WebsiteLocale } from "@zuse/i18n/registry";
import { languageAlternates } from "./localized-pages";
import { siteConfig } from "./seo";
/** hreflang map for the homepage. See `languageAlternates` for other pages. */
export const websiteAlternates = () => languageAlternates("/", siteConfig.url);
export const openGraphLocale = (locale: WebsiteLocale) =>
	({
		en: "en_US",
		fr: "fr_FR",
		de: "de_DE",
		"zh-Hans": "zh_CN",
		"zh-Hant": "zh_TW",
		ja: "ja_JP",
		ko: "ko_KR",
	})[locale];

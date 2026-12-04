import type { WebsiteLocale } from "@zuse/i18n/registry";

/** Locales with translated pricing, directory and Journal pages. */
export const CHINESE_LOCALES = ["zh-Hans", "zh-Hant"] as const;

export type ChineseLocale = (typeof CHINESE_LOCALES)[number];

export const isChineseLocale = (
	locale: WebsiteLocale | string,
): locale is ChineseLocale =>
	(CHINESE_LOCALES as readonly string[]).includes(locale);

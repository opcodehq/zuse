import type { WebsiteLocale } from "@/i18n/registry";
import type { Page, PageStory, Section } from "@/lib/pages";
import { englishMarketingCopy, type MarketingCopy, overlay } from "./marketing-source";

export { englishMarketingCopy, type MarketingCopy, overlay, textOnly } from "./marketing-source";

const files = import.meta.glob<{ default: unknown }>("../../i18n/locales/*/marketing/pages.json", { eager: true });

export function translationFile(locale: WebsiteLocale): unknown {
	for (const [path, mod] of Object.entries(files)) {
		if (path.includes(`/locales/${locale}/marketing/`)) return mod.default;
	}
	return undefined;
}

const cache = new Map<WebsiteLocale, MarketingCopy>();

/** All of this module's copy in `locale`, English where a string is missing. */
export function marketingCopy(locale: WebsiteLocale): MarketingCopy {
	let copy = cache.get(locale);
	if (!copy) {
		const english = englishMarketingCopy();
		copy = locale === "en" ? english : overlay(english, translationFile(locale));
		cache.set(locale, copy);
	}
	return copy;
}

export function localizedPage(section: Section, slug: string, locale: WebsiteLocale): Page | undefined {
	return marketingCopy(locale).pages[section][slug];
}

export function localizedStory(section: Section, slug: string, locale: WebsiteLocale): PageStory | undefined {
	return marketingCopy(locale).stories[section][slug];
}

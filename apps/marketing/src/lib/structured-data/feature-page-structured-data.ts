import type { WebsiteLocale } from "@/i18n/registry";
import { localizedPath } from "@/lib/localized-pages";
import { type Page, pagePath, type Section } from "@/lib/pages";
import { siteConfig } from "@/lib/seo";
import { createPageStructuredData } from "./page-structured-data";

/** WebPage, breadcrumb and FAQPage JSON-LD for a product or use-case page. */
export function createFeaturePageStructuredData(section: Section, page: Page, locale: WebsiteLocale = "en") {
	const path = localizedPath(pagePath(section, page.slug), locale);
	const url = new URL(path, siteConfig.url).toString();
	const base = createPageStructuredData({ path, name: page.name, description: page.seoDescription, inLanguage: locale });
	return {
		...base,
		"@graph": [
			...base["@graph"],
			{
				"@type": "FAQPage",
				"@id": `${url}#faq`,
				mainEntity: page.faq.map(({ q, a }) => ({
					"@type": "Question",
					name: q,
					acceptedAnswer: { "@type": "Answer", text: a },
				})),
			},
		],
	};
}

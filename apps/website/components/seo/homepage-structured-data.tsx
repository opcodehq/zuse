import {
	type WebsiteLocale,
	websiteLocales,
	websitePath,
} from "@zuse/i18n/registry";
import { loadWebsiteCatalog } from "@zuse/i18n/website/server";
import type { WebsiteCatalog } from "@zuse/i18n/website/types";
import { FAQ_ITEMS } from "@/lib/faq-items";
import { PRICING_PLANS } from "@/lib/pricing";
import { siteConfig } from "@/lib/seo";
import {
	DISCORD_URL,
	DOWNLOAD_URL,
	GITHUB_URL,
	INSTAGRAM_URL,
	X_URL,
} from "@/lib/site";

const offerFromPlan = (
	plan: (typeof PRICING_PLANS)[number],
	pricingUrl: string,
) => ({
	"@type": "Offer" as const,
	name: plan.name,
	url: pricingUrl,
	price: plan.offer.amount,
	priceCurrency: "USD",
	description: plan.offer.description,
	availability: `https://schema.org/${plan.offer.availability}`,
	...(plan.offer.billedMonthly
		? {
				priceSpecification: {
					"@type": "UnitPriceSpecification",
					price: plan.offer.amount,
					priceCurrency: "USD",
					unitCode: "MON",
					billingDuration: 1,
				},
			}
		: {}),
});

/**
 * Organization, WebSite and SoftwareApplication are one entity each across all
 * languages, so they keep a single @id and English text. The per-language
 * homepage gets its own WebPage and FAQPage nodes, so translated copy never
 * overwrites the English description of the shared entities.
 */
export const createHomepageStructuredData = (
	locale: WebsiteLocale,
	messages: WebsiteCatalog,
	english: WebsiteCatalog,
) => {
	const pricingUrl = new URL("/pricing", siteConfig.url).toString();
	const pageUrl = new URL(websitePath(locale), siteConfig.url).toString();
	return {
		"@context": "https://schema.org",
		"@graph": [
			{
				"@type": "Organization",
				"@id": `${siteConfig.url}/#organization`,
				name: siteConfig.name,
				url: siteConfig.url,
				logo: new URL(siteConfig.icon, siteConfig.url).toString(),
				sameAs: [GITHUB_URL, X_URL, INSTAGRAM_URL, DISCORD_URL],
			},
			{
				"@type": "WebSite",
				"@id": `${siteConfig.url}/#website`,
				name: siteConfig.name,
				url: siteConfig.url,
				description: english["landing:meta_description"],
				publisher: { "@id": `${siteConfig.url}/#organization` },
				inLanguage: [...websiteLocales],
			},
			{
				"@type": "WebPage",
				"@id": `${pageUrl}#webpage`,
				url: pageUrl,
				name: messages["landing:meta_title"],
				description: messages["landing:meta_description"],
				inLanguage: locale,
				isPartOf: { "@id": `${siteConfig.url}/#website` },
				about: { "@id": `${siteConfig.url}/#software` },
			},
			{
				"@type": "SoftwareApplication",
				"@id": `${siteConfig.url}/#software`,
				name: siteConfig.name,
				description: english["landing:meta_description"],
				url: siteConfig.url,
				downloadUrl: new URL(DOWNLOAD_URL, siteConfig.url).toString(),
				codeRepository: GITHUB_URL,
				applicationCategory: "DeveloperApplication",
				operatingSystem: ["macOS", "Windows", "Linux"],
				isAccessibleForFree: true,
				license: `${GITHUB_URL}/blob/main/LICENSE`,
				offers: PRICING_PLANS.map((plan) => offerFromPlan(plan, pricingUrl)),
				featureList: [
					"landing:schema_parallel",
					"landing:schema_worktrees",
					"landing:schema_environments",
					"landing:schema_tools",
					"landing:schema_subscriptions",
				].map((key) => english[key as keyof WebsiteCatalog]),
				publisher: { "@id": `${siteConfig.url}/#organization` },
			},
			{
				"@type": "FAQPage",
				"@id": `${pageUrl}#faq`,
				inLanguage: locale,
				isPartOf: { "@id": `${pageUrl}#webpage` },
				mainEntity: FAQ_ITEMS.map((item) => ({
					"@type": "Question",
					name: messages[item.question],
					acceptedAnswer: {
						"@type": "Answer",
						text: messages[item.answer],
					},
				})),
			},
		],
	};
};

export async function HomepageStructuredData({
	locale = "en",
}: {
	locale?: WebsiteLocale;
}) {
	const [messages, english] = await Promise.all([
		loadWebsiteCatalog(locale),
		loadWebsiteCatalog("en"),
	]);
	const structuredData = createHomepageStructuredData(locale, messages, english);
	return (
		<script
			type="application/ld+json"
			// biome-ignore lint/security/noDangerouslySetInnerHtml: The payload is static, trusted schema data and escapes opening tags.
			dangerouslySetInnerHTML={{
				__html: JSON.stringify(structuredData).replaceAll("<", "\\u003c"),
			}}
		/>
	);
}

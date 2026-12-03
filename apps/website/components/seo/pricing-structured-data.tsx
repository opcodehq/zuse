import { JsonLd } from "@/components/seo/json-ld";
import { PRICING_PLANS } from "@/lib/pricing";
import { siteConfig } from "@/lib/seo";

export function createPricingStructuredData(
	path = "/pricing",
	breadcrumb = "Pricing",
) {
	const url = new URL(path, siteConfig.url).toString();
	return {
		"@context": "https://schema.org",
		"@graph": [
			{
				"@type": "Product",
				"@id": `${url}#product`,
				name: siteConfig.name,
				description:
					"Zuse is an open source workspace for local and cloud coding agents. Local use is free during beta. Cloud is $1 for the first week, then $20 per month, or $50 per month for Cloud Max.",
				url,
				image: new URL(siteConfig.ogImage, siteConfig.url).toString(),
				brand: {
					"@type": "Organization",
					name: siteConfig.name,
					url: siteConfig.url,
				},
				offers: PRICING_PLANS.map(({ name, offer }) => ({
					"@type": "Offer",
					name,
					url,
					price: offer.amount,
					priceCurrency: "USD",
					description: offer.description,
					availability: `https://schema.org/${offer.availability}`,
					...(offer.billedMonthly
						? {
								priceSpecification: {
									"@type": "UnitPriceSpecification",
									price: offer.amount,
									priceCurrency: "USD",
									unitCode: "MON",
									billingDuration: 1,
								},
							}
						: {}),
				})),
			},
			{
				"@type": "BreadcrumbList",
				itemListElement: [
					{
						"@type": "ListItem",
						position: 1,
						name: siteConfig.name,
						item: siteConfig.url,
					},
					{ "@type": "ListItem", position: 2, name: breadcrumb, item: url },
				],
			},
		],
	};
}

export function PricingStructuredData({
	path,
	breadcrumb,
}: {
	path?: string;
	breadcrumb?: string;
} = {}) {
	return <JsonLd data={createPricingStructuredData(path, breadcrumb)} />;
}

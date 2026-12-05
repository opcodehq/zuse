import { type BlogFaqItem, faqPageJsonLd } from "@/lib/blog-faq";
import { siteConfig } from "@/lib/seo";
export function ArticleStructuredData({
	title,
	description,
	url,
	canonicalUrl,
	image,
	date,
	updated,
	author,
	faq,
	inLanguage = "en",
	journalName = "Journal",
	translationOf,
}: {
	title: string;
	description?: string;
	url: string;
	/** Absolute URL of the canonical version when it is hosted elsewhere. */
	canonicalUrl?: string;
	image: string;
	date: Date;
	updated?: Date;
	author: string;
	faq?: readonly BlogFaqItem[];
	inLanguage?: string;
	journalName?: string;
	/** Path of the English original when this post is a translation. */
	translationOf?: string;
}) {
	const absoluteUrl = new URL(url, siteConfig.url).toString();
	const faqPage = faqPageJsonLd(absoluteUrl, faq);
	const data = {
		"@context": "https://schema.org",
		"@graph": [
			{
				"@type": "BlogPosting",
				"@id": `${absoluteUrl}#article`,
				headline: title,
				description,
				url: canonicalUrl ?? absoluteUrl,
				mainEntityOfPage: canonicalUrl ?? absoluteUrl,
				datePublished: date.toISOString(),
				dateModified: (updated ?? date).toISOString(),
				image: new URL(image, siteConfig.url).toString(),
				author: { "@type": "Organization", name: author, url: siteConfig.url },
				publisher: {
					"@type": "Organization",
					name: "Zuse",
					url: siteConfig.url,
					logo: {
						"@type": "ImageObject",
						url: new URL(siteConfig.icon, siteConfig.url).toString(),
					},
				},
				inLanguage,
				...(translationOf
					? {
							translationOfWork: {
								"@id": `${new URL(translationOf, siteConfig.url).toString()}#article`,
							},
						}
					: {}),
			},
			{
				"@type": "BreadcrumbList",
				itemListElement: [
					{
						"@type": "ListItem",
						position: 1,
						name: journalName,
						item: `${siteConfig.url}/blog`,
					},
					{ "@type": "ListItem", position: 2, name: title, item: absoluteUrl },
				],
			},
			...(faqPage ? [faqPage] : []),
		],
	};
	return (
		<script
			type="application/ld+json"
			// biome-ignore lint/security/noDangerouslySetInnerHtml: Trusted article metadata serialized as JSON with opening tags escaped.
			dangerouslySetInnerHTML={{
				__html: JSON.stringify(data).replace(/</g, "\\u003c"),
			}}
		/>
	);
}

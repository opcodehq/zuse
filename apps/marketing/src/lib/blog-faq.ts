export type BlogFaqItem = { q: string; a: string };

/** schema.org FAQPage node for a post's frontmatter FAQ, or null when it has none. */
export function faqPageJsonLd(
	absoluteUrl: string,
	faq: readonly BlogFaqItem[] | undefined,
) {
	if (!faq?.length) return null;
	return {
		"@type": "FAQPage",
		"@id": `${absoluteUrl}#faq`,
		url: absoluteUrl,
		mainEntity: faq.map((item) => ({
			"@type": "Question",
			name: item.q,
			acceptedAnswer: { "@type": "Answer", text: item.a },
		})),
	};
}

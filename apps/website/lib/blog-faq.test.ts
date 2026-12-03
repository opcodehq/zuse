import { describe, expect, it } from "vitest";
import { faqPageJsonLd } from "./blog-faq";

describe("faqPageJsonLd", () => {
	it("returns null without questions", () => {
		expect(faqPageJsonLd("https://www.zuse.sh/blog/a", undefined)).toBeNull();
		expect(faqPageJsonLd("https://www.zuse.sh/blog/a", [])).toBeNull();
	});

	it("maps each question to a schema.org Question with an accepted answer", () => {
		expect(
			faqPageJsonLd("https://www.zuse.sh/blog/a", [
				{ q: "Is it free?", a: "Yes." },
			]),
		).toEqual({
			"@type": "FAQPage",
			"@id": "https://www.zuse.sh/blog/a#faq",
			url: "https://www.zuse.sh/blog/a",
			mainEntity: [
				{
					"@type": "Question",
					name: "Is it free?",
					acceptedAnswer: { "@type": "Answer", text: "Yes." },
				},
			],
		});
	});
});

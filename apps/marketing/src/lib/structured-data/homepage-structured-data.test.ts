import { catalog } from "@/i18n/catalog";
import { websiteLocales } from "@/i18n/registry";
import { describe, expect, it } from "vitest";
import { FAQ_ITEMS } from "@/lib/faq-items";
import {
	DISCORD_URL,
	GITHUB_URL,
	INSTAGRAM_URL,
	X_URL,
} from "@/lib/site";
import { createHomepageStructuredData } from "./homepage-structured-data";

describe("createHomepageStructuredData", () => {
	it("keeps Organization and WebSite entities, and mirrors visible FAQ text in FAQPage", async () => {
		const english = catalog("en");
		const data = createHomepageStructuredData("en", english, english);
		const organization = data["@graph"].find(
			(node) => node["@type"] === "Organization",
		);
		const website = data["@graph"].find((node) => node["@type"] === "WebSite");
		const software = data["@graph"].find(
			(node) => node["@type"] === "SoftwareApplication",
		);
		const faq = data["@graph"].find((node) => node["@type"] === "FAQPage");

		expect(organization).toMatchObject({
			"@type": "Organization",
			name: "Zuse",
			sameAs: [GITHUB_URL, X_URL, INSTAGRAM_URL, DISCORD_URL],
		});
		expect(website).toMatchObject({
			"@type": "WebSite",
			name: "Zuse",
			description: english["landing:meta_description"],
		});
		expect(software?.featureList).toContain(
			"AI Interns that coordinate issues, threads, and pull requests from Slack, Linear, or GitHub",
		);
		expect(software?.featureList).toContain(
			"Shared team memory across Interns with versioned TEAM.md, knowledge, and decisions",
		);
		expect(faq?.mainEntity).toEqual(
			FAQ_ITEMS.map((item) => ({
				"@type": "Question",
				name: english[item.question],
				acceptedAnswer: {
					"@type": "Answer",
					text: english[item.answer],
				},
			})),
		);
		expect(faq?.mainEntity?.[0]?.name).toBe("What is Zuse?");
		expect(faq?.mainEntity?.[0]?.acceptedAnswer?.text).toContain(
			"open-source coding-agent workspace at zuse.sh",
		);
		expect(JSON.stringify(data)).not.toMatch(/Zeus|seo|AEO|JSON-LD/i);
		JSON.parse(JSON.stringify(data).replaceAll("<", "\\u003c"));
	});

	it("uses each locale's FAQ copy on that language's FAQPage, with the same questions", async () => {
		const english = catalog("en");
		const catalogs = await Promise.all(
			websiteLocales.map(async (locale) => [
				locale,
				catalog(locale),
			] as const),
		);

		for (const [locale, messages] of catalogs) {
			for (const item of FAQ_ITEMS) {
				expect(messages[item.question]).toBeTruthy();
				expect(messages[item.answer]).toBeTruthy();
			}
			const data = createHomepageStructuredData(locale, messages, english);
			const faq = data["@graph"].find((node) => node["@type"] === "FAQPage");
			expect(faq?.inLanguage).toBe(locale);
			expect(faq?.mainEntity).toEqual(
				FAQ_ITEMS.map((item) => ({
					"@type": "Question",
					name: messages[item.question],
					acceptedAnswer: {
						"@type": "Answer",
						text: messages[item.answer],
					},
				})),
			);
		}
	});
});

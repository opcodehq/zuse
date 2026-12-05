import { describe, expect, it } from "vitest";
import { ArticleStructuredData } from "./article-structured-data";

const article = (updated?: Date) => {
	const element = ArticleStructuredData({
		title: "Reviewing cloud work",
		url: "/blog/reviewing-cloud-work",
		image: "/og.png",
		date: new Date("2026-09-24"),
		updated,
		author: "Zuse team",
	});
	return JSON.parse(element.props.dangerouslySetInnerHTML.__html)["@graph"][0];
};

describe("article freshness", () => {
	it("uses publication as the last modification for an unchanged article", () => {
		const data = article();
		expect(data.datePublished).toBe("2026-09-24T00:00:00.000Z");
		expect(data.dateModified).toBe(data.datePublished);
	});

	it("emits the editorial update date when supplied", () => {
		expect(article(new Date("2026-12-03")).dateModified).toBe(
			"2026-12-03T00:00:00.000Z",
		);
	});
});

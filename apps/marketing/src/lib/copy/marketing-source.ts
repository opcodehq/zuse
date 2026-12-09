import { type Page, PRODUCT_GROUPS, PRODUCT_PAGES, USE_CASE_GROUPS, USE_CASE_PAGES } from "@/lib/pages";
import { PRODUCT_STORIES } from "@/lib/stories/product";
import { USE_CASE_STORIES } from "@/lib/stories/use-cases";

/**
 * Translations for the product and use-case pages, the header menus and
 * /developers. English lives in TypeScript (lib/pages.ts, lib/stories/*, and
 * the objects below); each other locale has one JSON file,
 * i18n/locales/<locale>/marketing/pages.json, with the same shape as
 * `englishMarketingCopy()` but only the text. A string missing from a locale
 * falls back to English, and `marketing-copy.test.ts` fails until every
 * locale has every string.
 *
 * After changing English text, run `bun run copy:marketing` to write the
 * English JSON that translators work from (i18n/locales/en/marketing/pages.json).
 */

/** Fields that are data, not text: never translated, never sent to translators. */
const DATA_KEYS = new Set(["slug", "icon", "art", "related", "soon", "kind", "who", "brand", "tone", "people", "time", "href", "external", "id", "slugs"]);

/** Labels and sentences on the feature page template and the menus. */
export const FEATURE_UI_EN = {
	soonLabel: "Soon",
	readDocs: "Read the docs",
	idea: "The idea",
	how: "How it works",
	questions: "Questions",
	more: "Keep exploring",
	ctaTitle: "Your next pull request starts here.",
	ctaBody: "Free on your machine. Zuse Cloud is $1 for the first week.",
	seePricing: "See pricing",
	sections: { product: "Product", "use-cases": "Use cases" },
};

export const RESOURCES_EN = {
	columns: [
		{
			label: "Learn",
			items: [
				{ title: "Docs", blurb: "Set up Zuse and your agents." },
				{ title: "Blog", blurb: "How we build, and what we learn." },
				{ title: "Changelog", blurb: "Everything new, every release." },
				{ title: "Compare agents", blurb: "Cloud coding agents, side by side." },
			],
		},
		{
			label: "Build",
			items: [
				{ title: "Developers", blurb: "The Zuse API and CLI." },
				{ title: "GitHub", blurb: "Open source under AGPL-3.0." },
				{ title: "Discord", blurb: "Talk to the team and other users." },
			],
		},
	],
};

export const DEVELOPERS_EN = {
	metaTitle: "Developer Resources",
	metaDescription:
		"Zuse developer documentation, OpenAPI specification, agent instructions, API availability, and local MCP integration details.",
	eyebrow: "For developers and agents",
	title: "Build with Zuse.",
	intro: "Documentation, contracts, and tools for working with the open-source agent workspace.",
	resourcesLabel: "Resources",
	notesLabel: "API availability",
	resources: [
		{ title: "Documentation", description: "Set up Zuse, configure repositories, and understand local workspace behavior.", label: "Read Zuse documentation" },
		{ title: "OpenAPI specification", description: "Inspect the complete, typed contract for the public Zuse website API.", label: "Open openapi.json" },
		{ title: "Agent instructions", description: "Read when an agent should use Zuse, how to discover resources, and current product boundaries.", label: "Open llms.txt" },
		{ title: "Source code", description: "Explore Zuse’s source code and integration documentation.", label: "View source code" },
	],
	notes: [
		{
			title: "Public API",
			body: "The public web API currently contains one endpoint for registering Zuse Cloud interest. It does not expose repositories or sessions.",
		},
		{
			title: "Authentication",
			body: "The waitlist endpoint requires no authentication. Agent-provider credentials remain in each developer's local tools and are not part of the public web API.",
		},
		{
			title: "Webhooks",
			body: "Zuse does not currently publish a webhook API. Any future webhook contract will be added to the OpenAPI specification first.",
		},
	],
};

const bySlug = <T>(pages: Page[], pick: (page: Page) => T) => Object.fromEntries(pages.map((page) => [page.slug, pick(page)]));

/** Everything this module translates, in English, data fields included. */
export function englishMarketingCopy() {
	return {
		ui: FEATURE_UI_EN,
		groups: { product: PRODUCT_GROUPS, "use-cases": USE_CASE_GROUPS },
		pages: { product: bySlug(PRODUCT_PAGES, (p) => p), "use-cases": bySlug(USE_CASE_PAGES, (p) => p) },
		stories: { product: PRODUCT_STORIES, "use-cases": USE_CASE_STORIES },
		resources: RESOURCES_EN,
		developers: DEVELOPERS_EN,
	};
}

export type MarketingCopy = ReturnType<typeof englishMarketingCopy>;

/** The text of `value` only: data fields dropped, array positions kept. */
export function textOnly(value: unknown): unknown {
	if (typeof value === "string") return value;
	if (Array.isArray(value)) return value.map(textOnly);
	if (value && typeof value === "object") {
		const out: Record<string, unknown> = {};
		for (const [key, child] of Object.entries(value)) {
			if (DATA_KEYS.has(key) || typeof child === "boolean" || typeof child === "number") continue;
			out[key] = textOnly(child);
		}
		return out;
	}
	return value;
}

/** English with each string replaced by the translation at the same path, when there is one. */
export function overlay<T>(english: T, translated: unknown, key = ""): T {
	if (typeof english === "string") {
		return (!DATA_KEYS.has(key) && typeof translated === "string" && translated.trim() ? translated : english) as T;
	}
	if (Array.isArray(english)) {
		const list = Array.isArray(translated) ? translated : [];
		return english.map((item, i) => overlay(item, list[i], key)) as T;
	}
	if (english && typeof english === "object") {
		const source = translated && typeof translated === "object" ? (translated as Record<string, unknown>) : {};
		const out: Record<string, unknown> = {};
		for (const [k, child] of Object.entries(english)) out[k] = DATA_KEYS.has(k) ? child : overlay(child, source[k], k);
		return out as T;
	}
	return english;
}

import { describe, expect, it } from "vitest";
import { LEGAL_PAGES } from "@/lib/legal-pages";
import { GET as getHomepageMarkdown } from "./home.md/route";
import { GET as getLlmsText } from "./llms.txt/route";
import { GET as getLlmsFull } from "./llms-full.txt/route";
import {
	GET as getOpenApi,
	OPTIONS as getOpenApiOptions,
	POST as postOpenApi,
} from "./openapi.json/route";
import sitemap from "./sitemap";

describe("machine-readable routes", () => {
	it("serves homepage and instruction Markdown with cache-safe negotiation headers", async () => {
		for (const response of [getHomepageMarkdown(), getLlmsText(), getLlmsFull()]) {
			expect(response.status).toBe(200);
			expect(response.headers.get("content-type")).toContain("text/markdown");
			expect(response.headers.get("vary")).toContain("Accept");
			expect((await response.text()).length).toBeGreaterThan(500);
		}
	});

	it("publishes a cross-origin-readable OpenAPI document", async () => {
		const response = getOpenApi();
		expect(response.status).toBe(200);
		expect(response.headers.get("access-control-allow-origin")).toBe("*");
		expect(await response.json()).toMatchObject({ openapi: "3.1.0" });
	});

	it("returns structured errors and an explicit preflight contract for OpenAPI", async () => {
		const unsupported = postOpenApi();
		expect(unsupported.status).toBe(405);
		expect(await unsupported.json()).toMatchObject({
			error: { code: "METHOD_NOT_ALLOWED", resolution: expect.any(String) },
		});

		const preflight = getOpenApiOptions();
		expect(preflight.status).toBe(204);
		expect(preflight.headers.get("access-control-allow-methods")).toBe("GET");
	});

	it("includes Zuse developer resources in the sitemap", () => {
		expect(sitemap().some((entry) => entry.url.endsWith("/developers"))).toBe(
			true,
		);
		expect(
			sitemap().some((entry) => entry.url.endsWith("/cloud-coding-agents")),
		).toBe(true);
	});

	it("includes every public legal and trust page in the sitemap", () => {
		const paths = sitemap().map((entry) => new URL(entry.url).pathname);
		expect(paths).toEqual(
			expect.arrayContaining(LEGAL_PAGES.map((page) => page.path)),
		);
	});

	it("serves llms.txt with a single H1 and markdown links", async () => {
		const text = await getLlmsText().text();
		expect(text.match(/^# /gm)).toHaveLength(1);
		expect(text).toMatch(/^# Zuse$/m);
		const links = text.match(/\[[^\]]+\]\(https?:\/\/[^)\s]+\)/g) ?? [];
		expect(links.length).toBeGreaterThanOrEqual(1);
	});

	it("serves llms-full.txt with markdown links and no bare primary-link labels", async () => {
		const text = await getLlmsFull().text();
		expect(text.match(/^# /gm)).toHaveLength(1);
		const links = text.match(/\[[^\]]+\]\(https?:\/\/[^)\s]+\)/g) ?? [];
		expect(links.length).toBeGreaterThanOrEqual(1);
		expect(text).not.toMatch(/^- Website: https?:\/\//m);
		expect(text).toContain("[Compare cloud coding agents](");
	});

	it("points machines at the canonical docs guide, not its mirrored blog post", async () => {
		const docsGuide = "https://docs.zuse.sh/how-to/resume-with-another-provider";
		const mirror = "/blog/resume-coding-agent-session-with-another-provider";
		expect(await getLlmsFull().text()).toContain(docsGuide);
		expect(await getLlmsFull().text()).not.toContain(mirror);
		expect(
			sitemap().some((entry) => new URL(entry.url).pathname === mirror),
		).toBe(false);
	});
});

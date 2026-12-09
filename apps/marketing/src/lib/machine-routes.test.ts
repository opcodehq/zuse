import type { APIContext } from "astro";
import { describe, expect, it, vi } from "vitest";

vi.mock("astro:content", async () => {
	const { readBlogPosts } = await import("./test-support/blog-posts");
	return { getCollection: async () => readBlogPosts() };
});

import { GET as getHomepageMarkdown, ALL as otherHomepageMethod } from "../pages/home.md";
import { GET as getLlmsFull } from "../pages/llms-full.txt";
import { GET as getLlmsText } from "../pages/llms.txt";
import { GET as getManifest } from "../pages/manifest.webmanifest";
import * as openApi from "../pages/openapi.json";
import * as apiOpenApi from "../pages/api/openapi.json";
import * as waitlist from "../pages/api/waitlist";
import { GET as getRobots } from "../pages/robots.txt";
import { GET as getSitemap } from "../pages/sitemap.xml";

const context = {} as APIContext;
const call = async (route: (context: APIContext) => Response | Promise<Response>) => route(context);

describe("machine-readable routes", () => {
	it("serves homepage and instruction Markdown with cache-safe negotiation headers", async () => {
		for (const route of [getHomepageMarkdown, getLlmsText, getLlmsFull]) {
			const response = await call(route);
			expect(response.status).toBe(200);
			expect(response.headers.get("content-type")).toBe("text/markdown; charset=utf-8");
			expect(response.headers.get("cache-control")).toBe("public, max-age=0, s-maxage=3600");
			expect(response.headers.get("vary")).toBe("Accept");
			expect((await response.text()).length).toBeGreaterThan(500);
		}
	});

	it("rejects writes to the Markdown routes with an empty 405", async () => {
		const response = await call(otherHomepageMethod);
		expect(response.status).toBe(405);
		expect(await response.text()).toBe("");
	});

	it("publishes a cross-origin-readable OpenAPI document at both URLs", async () => {
		for (const route of [openApi, apiOpenApi]) {
			const response = await call(route.GET);
			expect(response.status).toBe(200);
			expect(response.headers.get("access-control-allow-origin")).toBe("*");
			expect(response.headers.get("cache-control")).toBe("public, max-age=0, s-maxage=3600");
			expect(await response.json()).toMatchObject({ openapi: "3.1.0" });
		}
	});

	it("returns structured errors and an explicit preflight contract for OpenAPI", async () => {
		const unsupported = await call(openApi.POST);
		expect(unsupported.status).toBe(405);
		expect(unsupported.headers.get("allow")).toBe("GET");
		expect(await unsupported.json()).toMatchObject({
			error: { code: "METHOD_NOT_ALLOWED", resolution: expect.any(String) },
		});

		const preflight = await call(openApi.OPTIONS);
		expect(preflight.status).toBe(204);
		expect(preflight.headers.get("access-control-allow-methods")).toBe("GET");
		expect(preflight.headers.get("access-control-allow-origin")).toBe("*");
	});

	it("serves llms.txt with a single H1 and markdown links", async () => {
		const text = await (await call(getLlmsText)).text();
		expect(text.match(/^# /gm)).toHaveLength(1);
		expect(text).toMatch(/^# Zuse$/m);
		const links = text.match(/\[[^\]]+\]\(https?:\/\/[^)\s]+\)/g) ?? [];
		expect(links.length).toBeGreaterThanOrEqual(1);
	});

	it("serves llms-full.txt with markdown links, the directory and the Journal", async () => {
		const text = await (await call(getLlmsFull)).text();
		expect(text.match(/^# /gm)).toHaveLength(1);
		expect(text).not.toMatch(/^- Website: https?:\/\//m);
		expect(text).toContain("[Compare cloud coding agents](");
		expect(text).toContain("## Journal\n\n- [");
		expect(text).toMatch(/\(https:\/\/www\.zuse\.sh\/blog\/conductor-alternative\) \(2026-\d\d-\d\d/);
	});

	it("points machines at the canonical docs guide, not its mirrored blog post", async () => {
		const docsGuide = "https://docs.zuse.sh/how-to/resume-with-another-provider";
		const mirror = "/blog/resume-coding-agent-session-with-another-provider";
		const text = await (await call(getLlmsFull)).text();
		expect(text).toContain(docsGuide);
		expect(text).not.toContain(mirror);
		expect(await (await call(getSitemap)).text()).not.toContain(mirror);
	});

	it("serves the sitemap, robots.txt and the web app manifest", async () => {
		const sitemap = await call(getSitemap);
		expect(sitemap.headers.get("content-type")).toBe("application/xml");
		const xml = await sitemap.text();
		expect(xml).toContain("<loc>https://www.zuse.sh/developers</loc>");
		expect(xml).toContain("<loc>https://www.zuse.sh/cloud-coding-agents</loc>");

		const robots = await call(getRobots);
		expect(robots.headers.get("content-type")).toBe("text/plain; charset=utf-8");
		expect(await robots.text()).toContain("Sitemap: https://www.zuse.sh/sitemap.xml");

		const manifest = await call(getManifest);
		expect(manifest.headers.get("content-type")).toBe("application/manifest+json");
		expect(await manifest.json()).toMatchObject({ name: "Zuse", start_url: "/", display: "standalone" });
	});

	it("documents the waitlist method contract", async () => {
		const unsupported = await call(waitlist.GET);
		expect(unsupported.status).toBe(405);
		expect(unsupported.headers.get("allow")).toBe("POST");
		const preflight = await call(waitlist.OPTIONS);
		expect(preflight.status).toBe(204);
		expect(preflight.headers.get("access-control-allow-methods")).toBe("POST");
	});
});

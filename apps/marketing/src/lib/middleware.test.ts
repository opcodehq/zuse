import type { APIContext, MiddlewareNext } from "astro";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("astro:middleware", () => ({ defineMiddleware: <T>(handler: T) => handler }));

import { onRequest } from "../middleware";
import { GET as getHomepageMarkdown } from "../pages/home.md";
import { ALL as apiNotFound } from "../pages/api/[...path]";

const html = () =>
	new Response("<!doctype html>", { headers: { "Content-Type": "text/html; charset=utf-8" } });

async function run(path: string, headers: Record<string, string> = {}, next: () => Response | Promise<Response> = html) {
	const url = new URL(`https://www.zuse.sh${path}`);
	const request = new Request(url, { headers });
	const response = await (onRequest as (context: APIContext, next: MiddlewareNext) => Promise<Response>)(
		{ request, url } as APIContext,
		(async () => next()) as MiddlewareNext,
	);
	return response;
}

afterEach(() => vi.unstubAllGlobals());

describe("middleware", () => {
	it("serves the homepage Markdown representation at the same URL", async () => {
		const fetchMock = vi.fn(async (input: string | URL | Request) => {
			expect(String(input)).toBe("https://www.zuse.sh/home.md");
			return getHomepageMarkdown({} as APIContext);
		});
		vi.stubGlobal("fetch", fetchMock);
		const response = await run("/", { Accept: "text/markdown" });
		expect(response.status).toBe(200);
		expect(response.headers.get("content-type")).toBe("text/markdown; charset=utf-8");
		expect(response.headers.get("cache-control")).toBe("public, max-age=0, s-maxage=3600");
		expect(response.headers.get("vary")).toBe("Accept, Accept-Encoding");
		expect(response.headers.get("link")).toBe('</home.md>; rel="alternate"; type="text/markdown"');
		expect(await response.text()).toMatch(/^# Zuse/);
		expect(fetchMock).toHaveBeenCalledOnce();
	});

	it("keeps HTML as the browser default and marks the cache variant", async () => {
		const response = await run("/", { Accept: "text/html, */*;q=0.8", "Accept-Language": "fr" });
		expect(response.status).toBe(200);
		expect(response.headers.get("vary")).toBe("Accept, Accept-Encoding");
		expect(response.headers.get("cache-control") ?? "").not.toContain("private");
		expect(response.headers.get("accept-ch")).toBe("Sec-CH-UA-Arch");
		expect(response.headers.get("location")).toBeNull();
	});

	it("requests the architecture hint on other pages", async () => {
		const response = await run("/fr", { Accept: "text/html" });
		expect(response.headers.get("accept-ch")).toBe("Sec-CH-UA-Arch");
	});

	it("returns a structured 406 for unsupported homepage media types", async () => {
		const response = await run("/", { Accept: "application/xml" });
		expect(response.status).toBe(406);
		expect(response.headers.get("vary")).toBe("Accept, Accept-Encoding");
		expect(await response.json()).toMatchObject({
			error: { code: "NOT_ACCEPTABLE", resolution: expect.any(String) },
		});
	});

	it("returns a recoverable Markdown 404 for unknown paths", async () => {
		const response = await run("/path-that-does-not-exist", { Accept: "text/markdown" }, () => new Response("", { status: 404 }));
		expect(response.status).toBe(404);
		expect(response.headers.get("content-type")).toContain("text/markdown");
		expect(await response.text()).toContain("/sitemap.xml");
	});

	it("lets known pages and machine routes through for Markdown clients", async () => {
		for (const path of ["/pricing", "/llms-full.txt", "/cloud-coding-agents", "/privacy"]) {
			const response = await run(path, { Accept: "text/markdown" });
			expect(response.status).toBe(200);
		}
	});
});

describe("unknown API routes", () => {
	it("return structured JSON that points at the OpenAPI document", async () => {
		const response = await apiNotFound({} as APIContext);
		expect(response.status).toBe(404);
		expect(response.headers.get("content-type")).toContain("application/json");
		expect(await response.json()).toMatchObject({
			error: { code: "NOT_FOUND", resolution: expect.stringContaining("openapi") },
		});
	});
});

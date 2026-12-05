import { after } from "next/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { captureDownloadResolution } from "@/lib/download-analytics";
import { GITHUB_API_URL, GITHUB_URL, RELEASES_URL } from "@/lib/site";
import { GET } from "./route";

vi.mock("next/server", async (importOriginal) => ({
	...(await importOriginal<typeof import("next/server")>()),
	after: vi.fn(),
}));

vi.mock("@/lib/download-analytics", () => ({
	captureDownloadResolution: vi.fn(),
}));

afterEach(() => {
	vi.clearAllMocks();
	vi.unstubAllGlobals();
	vi.unstubAllEnvs();
});

const names = [
	"macos-aarch64.dmg",
	"macos-x86_64.dmg",
	"windows-x86_64-setup.exe",
	"linux-aarch64.deb",
	"linux-x86_64.deb",
];
const assets = names.map((name) => ({
	name: `zuse-0.27.14-${name}`,
	browser_download_url: `${GITHUB_URL}/releases/download/v0.27.14/zuse-0.27.14-${name}`,
}));
const request = (query: string, userAgent = "", headers = {}) =>
	new Request(`https://www.zuse.sh/download${query}`, {
		headers: { "user-agent": userAgent, ...headers },
	});

describe("installer downloads", () => {
	it.each([
		["", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", "macos-aarch64.dmg"],
		["?platform=macos&arch=arm64", "", "macos-aarch64.dmg"],
		["?platform=macos&arch=x86_64", "", "macos-x86_64.dmg"],
		["?platform=linux", "Mozilla/5.0 (X11; Linux x86_64)", "linux-x86_64.deb"],
		["?platform=linux&format=deb&arch=aarch64", "", "linux-aarch64.deb"],
		[
			"",
			"Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
			"windows-x86_64-setup.exe",
		],
	])("starts an installer download for %s %s", async (query, userAgent, installer) => {
		const fetcher = vi.fn().mockResolvedValue(Response.json({ assets }));
		vi.stubGlobal("fetch", fetcher);
		const response = await GET(request(query, userAgent));
		expect(response.status).toBe(307);
		expect(response.headers.get("location")).toBe(
			`${GITHUB_URL}/releases/download/v0.27.14/zuse-0.27.14-${installer}`,
		);
		expect(response.headers.get("cache-control")).toBe("private, no-store");
		expect(fetcher).toHaveBeenCalledWith(
			`${GITHUB_API_URL}/releases/latest`,
			expect.objectContaining({ next: { revalidate: 300 } }),
		);
	});

	it("uses the browser architecture client hint", async () => {
		vi.stubGlobal(
			"fetch",
			vi.fn().mockResolvedValue(Response.json({ assets })),
		);
		const response = await GET(
			request("?platform=macos", "", { "sec-ch-ua-arch": '"arm"' }),
		);
		expect(response.headers.get("location")).toContain("macos-aarch64.dmg");
	});

	it("uses an x86 browser architecture hint before the macOS default", async () => {
		vi.stubGlobal(
			"fetch",
			vi.fn().mockResolvedValue(Response.json({ assets })),
		);
		const response = await GET(
			request("?platform=macos", "", { "sec-ch-ua-arch": '"x86"' }),
		);
		expect(response.headers.get("location")).toContain("macos-x86_64.dmg");
	});

	it("offers the inventory to mobile clients without requesting a desktop installer", async () => {
		const fetcher = vi.fn();
		vi.stubGlobal("fetch", fetcher);
		const response = await GET(
			request("", "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0)"),
		);
		expect(response.headers.get("location")).toBe(RELEASES_URL);
		expect(fetcher).not.toHaveBeenCalled();
	});

	it.each([
		() => Promise.resolve(new Response(null, { status: 429 })),
		() => Promise.resolve(Response.json({ assets: [] })),
		() => Promise.resolve(Response.json({ assets: null })),
		() => Promise.resolve(new Response("invalid JSON")),
		() => Promise.reject(new Error("timeout")),
		() =>
			Promise.resolve(
				Response.json({
					assets: [
						{
							name: "macos-x86_64.dmg",
							browser_download_url: "https://example.com/untrusted.dmg",
						},
					],
				}),
			),
	])("keeps downloads accessible when no valid installer can be resolved", async (fetcher) => {
		vi.stubGlobal("fetch", vi.fn(fetcher));
		expect(
			(await GET(request("?platform=macos"))).headers.get("location"),
		).toBe(RELEASES_URL);
	});
});

it.each([
	["?platform=macos", assets, "installer"],
	["?platform=macos", [], "releases_fallback"],
	["", [], "releases_page"],
])("reports the actual resolution outcome for %s", async (query, releaseAssets, outcome) => {
	vi.stubEnv("NODE_ENV", "production");
	vi.stubGlobal(
		"fetch",
		vi.fn().mockResolvedValue(Response.json({ assets: releaseAssets })),
	);
	await GET(request(query));
	const callback = vi.mocked(after).mock.calls[0][0];
	if (typeof callback !== "function")
		throw new Error("Expected a deferred analytics callback");
	await callback();
	expect(captureDownloadResolution).toHaveBeenCalledWith(
		expect.objectContaining({ outcome }),
	);
});

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FRESH_MS, findInstaller, type KnownRelease, readReleaseForBuild } from "./latest-release";
import { GITHUB_URL } from "./site";

const NOW = 1_800_000_000_000;
const url = (version: string) =>
	`${GITHUB_URL}/releases/download/v${version}/zuse-${version}-macos-aarch64.dmg`;
const release = (version: string, savedAt = NOW): KnownRelease => ({
	savedAt,
	assets: [{ name: `zuse-${version}-macos-aarch64.dmg`, browser_download_url: url(version) }],
});
const memoryCache = (saved?: KnownRelease) => {
	let body = saved && JSON.stringify(saved);
	return {
		match: async () => (body ? new Response(body) : undefined),
		put: async (_key: string, response: Response) => {
			body = await response.text();
		},
	};
};
const github = (version: string) =>
	vi.fn<typeof fetch>(async () => Response.json({ assets: release(version).assets }));
const refused = () =>
	vi.fn<typeof fetch>(
		async () => new Response("", { status: 403, headers: { "x-ratelimit-remaining": "0" } }),
	);
const find = (options: Partial<Parameters<typeof findInstaller>[0]>) =>
	findInstaller({
		target: "macos",
		architecture: "aarch64",
		builtWith: null,
		now: NOW,
		...options,
	});

beforeEach(() => void vi.spyOn(console, "warn").mockImplementation(() => {}));
afterEach(() => void vi.restoreAllMocks());

describe("findInstaller", () => {
	it("asks GitHub once and reuses the answer while it is fresh", async () => {
		const cache = memoryCache();
		const fetcher = github("2.0.0");
		expect(await find({ cache, fetcher })).toBe(url("2.0.0"));
		expect(await find({ cache, fetcher, now: NOW + FRESH_MS - 1 })).toBe(url("2.0.0"));
		expect(fetcher).toHaveBeenCalledTimes(1);
	});

	it("picks up a new release once the saved answer is old", async () => {
		const cache = memoryCache(release("1.0.0", NOW - FRESH_MS));
		expect(await find({ cache, fetcher: github("2.0.0") })).toBe(url("2.0.0"));
	});

	it("uses the saved answer when GitHub refuses, and logs the status", async () => {
		const cache = memoryCache(release("2.0.0", NOW - FRESH_MS));
		const builtWith = release("1.0.0", NOW - 2 * FRESH_MS);
		expect(await find({ cache, builtWith, fetcher: refused() })).toBe(url("2.0.0"));
		expect(console.warn).toHaveBeenCalledWith(
			expect.any(String),
			expect.objectContaining({ status: 403, rateLimitRemaining: "0" }),
		);
	});

	it("prefers the build's release when it is newer than the saved one", async () => {
		const cache = memoryCache(release("1.0.0", NOW - 3 * FRESH_MS));
		const builtWith = release("2.0.0", NOW - 2 * FRESH_MS);
		expect(await find({ cache, builtWith, fetcher: refused() })).toBe(url("2.0.0"));
	});

	it("still finds an installer with no cache, a timeout, or a release without files", async () => {
		const builtWith = release("1.0.0", NOW - FRESH_MS);
		const timeout = vi.fn<typeof fetch>().mockRejectedValue(new Error("timeout"));
		const empty = vi.fn<typeof fetch>(async () => Response.json({ assets: [] }));
		expect(await find({ builtWith, fetcher: timeout })).toBe(url("1.0.0"));
		expect(await find({ builtWith, fetcher: empty })).toBe(url("1.0.0"));
	});

	it("never sends visitors to a file outside our releases", async () => {
		const fetcher = vi.fn<typeof fetch>(async () =>
			Response.json({
				assets: [
					{ name: "zuse-9-macos-aarch64.dmg", browser_download_url: "https://example.com/zuse.dmg" },
				],
			}),
		);
		expect(await find({ fetcher })).toBeNull();
	});
});

describe("readReleaseForBuild", () => {
	it("keeps only the installers that exist", async () => {
		const fetcher = vi.fn<typeof fetch>(async (input) => {
			const address = String(input);
			if (address.endsWith("/releases/latest"))
				return new Response(null, {
					status: 302,
					headers: { location: `${GITHUB_URL}/releases/tag/v2.0.0` },
				});
			return new Response(null, { status: address === url("2.0.0") ? 302 : 404 });
		});
		expect(await readReleaseForBuild(fetcher, NOW)).toEqual(release("2.0.0"));
	});

	it("does not stop the build when GitHub is down", async () => {
		const fetcher = vi.fn<typeof fetch>().mockRejectedValue(new Error("offline"));
		expect(await readReleaseForBuild(fetcher)).toBeNull();
	});
});

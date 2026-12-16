import {
	type DownloadArchitecture,
	type DownloadTarget,
	type ReleaseAsset,
	selectReleaseAsset,
} from "./download.ts";
import { GITHUB_API_URL, GITHUB_URL, RELEASES_URL } from "./site.ts";

/** The installers of one release, and when we learned it was the latest (ms). */
export type KnownRelease = { savedAt: number; assets: ReleaseAsset[] };

/** The part of Cloudflare's Cache this module uses. */
export type ReleaseCache = {
	match(key: string): Promise<Response | undefined>;
	put(key: string, response: Response): Promise<void>;
};

const ASSET_PREFIX = `${GITHUB_URL}/releases/download/`;
const CACHE_KEY = "https://www.zuse.sh/_internal/latest-release.json";
/** How long a saved answer is used without asking GitHub again. */
export const FRESH_MS = 5 * 60_000;
/** How long it is kept for when GitHub refuses. */
const KEEP_SECONDS = 30 * 24 * 60 * 60;

const parseAssets = (value: unknown): ReleaseAsset[] =>
	Array.isArray(value)
		? value
				.filter(
					(asset): asset is ReleaseAsset =>
						typeof asset?.name === "string" &&
						typeof asset?.browser_download_url === "string" &&
						asset.browser_download_url.startsWith(ASSET_PREFIX),
				)
				.map(({ name, browser_download_url }) => ({ name, browser_download_url }))
		: [];

async function readSaved(cache: ReleaseCache | undefined): Promise<KnownRelease | null> {
	try {
		const saved = await (await cache?.match(CACHE_KEY))?.json();
		const assets = parseAssets(saved?.assets);
		return typeof saved?.savedAt === "number" && assets.length > 0
			? { savedAt: saved.savedAt, assets }
			: null;
	} catch {
		return null;
	}
}

async function askGitHub(fetcher: typeof fetch, now: number): Promise<KnownRelease | null> {
	try {
		const response = await fetcher(`${GITHUB_API_URL}/releases/latest`, {
			headers: { Accept: "application/vnd.github+json", "User-Agent": "zuse-website" },
			signal: AbortSignal.timeout(5_000),
		});
		if (!response.ok) {
			console.warn("download: GitHub refused the latest release", {
				status: response.status,
				rateLimitRemaining: response.headers.get("x-ratelimit-remaining"),
				retryAfter: response.headers.get("retry-after"),
			});
			return null;
		}
		const release = await response.json();
		const assets = parseAssets(release?.assets);
		if (assets.length > 0) return { savedAt: now, assets };
		console.warn("download: the latest release has no files");
	} catch (error) {
		console.warn("download: could not reach GitHub", { error: String(error) });
	}
	return null;
}

/**
 * Finds the installer to send a visitor to. GitHub limits anonymous API calls
 * per IP address, and Cloudflare sites share addresses, so any call can be
 * refused. The last good answer and the release known at build time stand in.
 */
export async function findInstaller({
	target,
	architecture,
	builtWith,
	cache,
	waitUntil,
	fetcher = fetch,
	now = Date.now(),
}: {
	target: DownloadTarget;
	architecture: DownloadArchitecture;
	builtWith: KnownRelease | null;
	cache?: ReleaseCache;
	waitUntil?: (work: Promise<unknown>) => void;
	fetcher?: typeof fetch;
	now?: number;
}): Promise<string | null> {
	const pick = (release: KnownRelease | null) =>
		release && selectReleaseAsset(release.assets, target, architecture);

	const saved = await readSaved(cache);
	if (saved && now - saved.savedAt < FRESH_MS) {
		const asset = pick(saved);
		if (asset) return asset.browser_download_url;
	}

	const latest = await askGitHub(fetcher, now);
	if (latest && cache) {
		const save = cache
			.put(
				CACHE_KEY,
				Response.json(latest, { headers: { "Cache-Control": `max-age=${KEEP_SECONDS}` } }),
			)
			.catch((error) => console.warn("download: could not save the release", String(error)));
		if (waitUntil) waitUntil(save);
		else await save;
	}

	// Newest knowledge first: a deploy can be more recent than the saved answer.
	const known = [latest, saved, builtWith]
		.filter((release) => release !== null)
		.sort((a, b) => b.savedAt - a.savedAt);
	for (const release of known) {
		const asset = pick(release);
		if (asset) return asset.browser_download_url;
	}
	return null;
}

const installerNames = (version: string) => [
	`zuse-${version}-macos-aarch64.dmg`,
	`zuse-${version}-macos-x86_64.dmg`,
	`zuse-${version}-windows-x86_64-setup.exe`,
	`zuse-${version}-linux-aarch64.deb`,
	`zuse-${version}-linux-x86_64.deb`,
];

/**
 * The latest release for the build to carry. Uses the public release page and
 * files instead of the API, so the build can't hit the API's limit. Only files
 * that exist are kept.
 */
export async function readReleaseForBuild(
	fetcher: typeof fetch = fetch,
	now = Date.now(),
): Promise<KnownRelease | null> {
	try {
		const signal = AbortSignal.timeout(15_000);
		const page = await fetcher(`${RELEASES_URL}/latest`, { redirect: "manual", signal });
		const tag = page.headers.get("location")?.match(/\/releases\/tag\/(v[\w.-]+)$/)?.[1];
		if (!tag) return null;
		const found = await Promise.all(
			installerNames(tag.slice(1)).map(async (name) => {
				const url = `${ASSET_PREFIX}${tag}/${name}`;
				const file = await fetcher(url, { method: "HEAD", redirect: "manual", signal });
				return file.status === 302 || file.ok ? [{ name, browser_download_url: url }] : [];
			}),
		);
		const assets = found.flat();
		return assets.length > 0 ? { savedAt: now, assets } : null;
	} catch {
		return null;
	}
}

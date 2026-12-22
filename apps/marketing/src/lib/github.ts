import { GITHUB_API_URL } from "@/lib/site";

const CACHE_TTL_MS = 60 * 60 * 1000;
const FAILURE_RETRY_MS = 60 * 1000;
const FETCH_TIMEOUT_MS = 500;

let cachedStars: number | null | undefined;
let cachedAt = 0;
let inFlight: Promise<number | null> | null = null;

async function fetchGitHubStars(): Promise<number | null> {
	try {
		const response = await fetch(GITHUB_API_URL, {
			headers: { Accept: "application/vnd.github+json", "User-Agent": "zuse-web" },
			signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
		});
		if (!response.ok) return null;
		const repository: unknown = await response.json();
		if (
			typeof repository === "object" &&
			repository !== null &&
			"stargazers_count" in repository &&
			typeof repository.stargazers_count === "number"
		) {
			return repository.stargazers_count;
		}
		return null;
	} catch {
		return null;
	}
}

function refreshStars(): Promise<number | null> {
	if (!inFlight) {
		inFlight = fetchGitHubStars()
			.then((stars) => {
				if (stars !== null || cachedStars === undefined) cachedStars = stars;
				cachedAt = Date.now();
				return cachedStars;
			})
			.finally(() => {
				inFlight = null;
			});
	}
	return inFlight;
}

/**
 * Star count for the header, cached in memory for 1 hour with stale-while-revalidate
 * so SSR requests (such as `/`) do not block TTFB on the GitHub API.
 */
export async function getGitHubStars(options?: {
	waitUntil?: (work: Promise<unknown>) => void;
}): Promise<number | null> {
	const now = Date.now();
	if (cachedStars !== undefined) {
		const ttl = cachedStars === null ? FAILURE_RETRY_MS : CACHE_TTL_MS;
		if (now - cachedAt >= ttl) {
			const refresh = refreshStars();
			options?.waitUntil?.(refresh);
			void refresh;
		}
		return cachedStars;
	}
	return refreshStars();
}

import { GITHUB_API_URL } from "@/lib/site";

/** Star count for the header, read at build time; null when GitHub is unreachable. */
export async function getGitHubStars(): Promise<number | null> {
	try {
		const response = await fetch(GITHUB_API_URL, {
			headers: { Accept: "application/vnd.github+json", "User-Agent": "zuse-web" },
			signal: AbortSignal.timeout(1500),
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

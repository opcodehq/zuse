/** Path for a single release's full notes. Versions are URL-safe (e.g. 0.27.14). */
export function changelogPath(version: string): string {
	return `/changelog/${encodeURIComponent(version)}`;
}

/** "December 6, 2026" for a release date; "Unreleased" when there is none. */
export function formatReleaseDate(date: string | null): string {
	if (!date) return "Unreleased";
	const parsed = new Date(`${date}T00:00:00Z`);
	if (Number.isNaN(parsed.getTime())) return date;
	return parsed.toLocaleDateString("en-US", {
		year: "numeric",
		month: "long",
		day: "numeric",
		timeZone: "UTC",
	});
}

/** The meta description of a release page, as the previous site wrote it. */
export function releaseDescription(release: { version: string; date: string | null }): string {
	const when = release.date ? ` (${formatReleaseDate(release.date)})` : "";
	return `Explore Zuse ${release.version}${when}: new features, improvements, and bug fixes for local and cloud coding agents. Read the full release notes.`;
}

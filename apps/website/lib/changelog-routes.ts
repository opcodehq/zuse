/** Path for a single release's full notes. Versions are URL-safe (e.g. 0.27.14). */
export function changelogPath(version: string): string {
	return `/changelog/${encodeURIComponent(version)}`;
}

export const CHANGELOG_INDEX_FULL_NOTES = 5;

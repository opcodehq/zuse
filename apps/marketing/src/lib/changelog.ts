import source from "../../../../CHANGELOG.md?raw";

export type Release = {
	version: string;
	date: string | null;
	sections: { title: string; items: string[] }[];
};

/**
 * Parses the repository's CHANGELOG.md. Accepts "## 0.26.1 - 2026-11-15" and
 * "## [0.26.1] - 2026-11-15" headings; drops Unreleased and empty releases.
 */
export function parseChangelog(source: string): Release[] {
	const releases: Release[] = [];
	let release: Release | null = null;
	let section: Release["sections"][number] | null = null;

	for (const line of source.split(/\r?\n/)) {
		const heading = line.match(/^## \[?([^\]\s]+)\]?(?:\s*[-–]\s*(\d{4}-\d{2}-\d{2}))?\s*$/);
		if (heading) {
			if (release) releases.push(release);
			release = { version: heading[1], date: heading[2] ?? null, sections: [] };
			section = null;
			continue;
		}
		const sectionHeading = line.match(/^### (.+)$/);
		if (sectionHeading && release) {
			const title = sectionHeading[1].trim();
			section = release.sections.find((s) => s.title === title) ?? null;
			if (!section) {
				section = { title, items: [] };
				release.sections.push(section);
			}
			continue;
		}
		if (line.startsWith("- ") && section) {
			section.items.push(line.slice(2).trim());
		} else if (/^\s{2,}\S/.test(line) && section?.items.length) {
			section.items[section.items.length - 1] += ` ${line.trim()}`;
		}
	}
	if (release) releases.push(release);
	return releases.filter(
		(r) => r.version.toLowerCase() !== "unreleased" && r.sections.some((s) => s.items.length > 0),
	);
}

/** The repository's root CHANGELOG.md, bundled at build time. */
export function getReleases(): Release[] {
	return parseChangelog(source);
}

const escape = (s: string) =>
	s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/** Inline markdown for a changelog bullet: `code`, **bold** and [links](url). */
export function inlineMarkdown(text: string): string {
	return escape(text)
		.replace(/`([^`]+)`/g, "<code>$1</code>")
		.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
		.replace(/\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)/g, '<a href="$2">$1</a>');
}

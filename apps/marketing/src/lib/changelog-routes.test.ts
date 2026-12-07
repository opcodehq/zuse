import { describe, expect, it } from "vitest";
import { getReleases } from "./changelog";
import { changelogPath, formatReleaseDate, releaseDescription } from "./changelog-routes";

describe("changelog routes", () => {
	it("encodes the version into the path", () => {
		expect(changelogPath("0.27.14")).toBe("/changelog/0.27.14");
		expect(changelogPath("0.26.0-preview.5")).toBe("/changelog/0.26.0-preview.5");
		expect(changelogPath("1.0 beta")).toBe("/changelog/1.0%20beta");
	});

	it("formats release dates in UTC", () => {
		expect(formatReleaseDate("2026-11-15")).toBe("November 15, 2026");
		expect(formatReleaseDate(null)).toBe("Unreleased");
		expect(formatReleaseDate("soon")).toBe("soon");
	});

	it("writes the release description with and without a date", () => {
		expect(releaseDescription({ version: "0.26.1", date: "2026-11-15" })).toBe(
			"Explore Zuse 0.26.1 (November 15, 2026): new features, improvements, and bug fixes for local and cloud coding agents. Read the full release notes.",
		);
		expect(releaseDescription({ version: "0.26.1", date: null })).toBe(
			"Explore Zuse 0.26.1: new features, improvements, and bug fixes for local and cloud coding agents. Read the full release notes.",
		);
	});

	it("gives every release a unique URL-safe path", () => {
		const paths = getReleases().map((release) => changelogPath(release.version));
		expect(new Set(paths).size).toBe(paths.length);
		for (const path of paths) expect(path).toMatch(/^\/changelog\/[\w.%-]+$/);
	});
});

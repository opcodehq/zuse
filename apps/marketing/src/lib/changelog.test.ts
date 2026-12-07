import { describe, expect, test } from "vitest";
import { inlineMarkdown, parseChangelog } from "./changelog";

describe("parseChangelog", () => {
	test("reads releases, sections and wrapped bullets, and skips Unreleased", () => {
		const releases = parseChangelog(
			[
				"## Unreleased",
				"### Added",
				"- Not yet",
				"## [0.2.0] - 2026-12-01",
				"### Added",
				"- First line",
				"  continues here",
				"### Fixed",
				"- A bug",
				"## 0.1.0 - 2026-11-01",
				"### Changed",
			].join("\n"),
		);
		expect(releases).toEqual([
			{
				version: "0.2.0",
				date: "2026-12-01",
				sections: [
					{ title: "Added", items: ["First line continues here"] },
					{ title: "Fixed", items: ["A bug"] },
				],
			},
		]);
	});
});

describe("inlineMarkdown", () => {
	test("escapes HTML before adding code, bold and links", () => {
		expect(inlineMarkdown("Run `<cmd>` **now**, see [docs](https://docs.zuse.sh)")).toBe(
			'Run <code>&lt;cmd&gt;</code> <strong>now</strong>, see <a href="https://docs.zuse.sh">docs</a>',
		);
	});
});

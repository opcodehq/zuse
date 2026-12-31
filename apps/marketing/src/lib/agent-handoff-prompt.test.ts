import { describe, expect, it } from "vitest";
import { EMPTY_HANDOFF, generateHandoffPrompt, SAMPLE_HANDOFF } from "./agent-handoff-prompt";

describe("agent-handoff-prompt", () => {
	it("formats all populated sections into clean markdown", () => {
		const { prompt, wordCount } = generateHandoffPrompt(SAMPLE_HANDOFF);
		expect(prompt).toContain("## Goal");
		expect(prompt).toContain("Branch: `feat/invoice-csv-export`");
		expect(prompt).toContain("Working directory: `../acme-csv-export`");
		expect(prompt).toContain("## Done so far\n- Implemented formatInvoiceCsv()");
		expect(prompt).toContain("## Files touched\n- `src/lib/csv.ts`");
		expect(prompt).toContain("## Failing tests or open errors\n```text");
		expect(prompt).toContain("## Next steps\n1. Make `endDate` default to today");
		expect(prompt).toContain("## Constraints\n- Do not add new dependencies");
		expect(prompt).toContain("git status");
		expect(wordCount).toBeGreaterThan(40);
	});

	it("omits empty sections cleanly", () => {
		const { prompt } = generateHandoffPrompt({
			...EMPTY_HANDOFF,
			target: "codex",
			goal: "Fix flaky auth test",
			inspectGitFirst: false,
		});
		expect(prompt).toContain("Codex");
		expect(prompt).toContain("## Goal\nFix flaky auth test");
		expect(prompt).not.toContain("## Files touched");
		expect(prompt).not.toContain("## Failing tests");
		expect(prompt).not.toContain("## Before editing");
	});

	it("normalizes existing bullet prefixes in list fields", () => {
		const { prompt } = generateHandoffPrompt({
			...EMPTY_HANDOFF,
			done: "- First item\n* Second item\n• Third item",
			inspectGitFirst: false,
		});
		expect(prompt).toContain("- First item\n- Second item\n- Third item");
		expect(prompt).not.toContain("- - First");
	});
});

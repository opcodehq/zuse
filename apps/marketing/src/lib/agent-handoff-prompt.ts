/**
 * Builds a structured handoff prompt for moving an in-progress task
 * to another coding agent after hitting a usage limit.
 * Everything runs in the browser; nothing is sent anywhere.
 */

export type HandoffTarget = "any" | "claude-code" | "codex" | "cursor";

export interface HandoffInput {
	target: HandoffTarget;
	goal: string;
	branch: string;
	worktreePath: string;
	done: string;
	filesTouched: string;
	failingTests: string;
	nextSteps: string;
	constraints: string;
	inspectGitFirst: boolean;
}

export const SAMPLE_HANDOFF: HandoffInput = {
	target: "any",
	goal: "Add CSV export for the monthly invoices table, including date range filters and RFC 4180 quoting.",
	branch: "feat/invoice-csv-export",
	worktreePath: "../acme-csv-export",
	done: "Implemented formatInvoiceCsv() in src/lib/csv.ts\nWired GET /api/invoices/export route with date filter params\nAdded unit tests for commas, quotes, and newlines",
	filesTouched: "src/lib/csv.ts\nsrc/lib/csv.test.ts\nsrc/routes/api/invoices/export.ts",
	failingTests: "FAIL src/routes/api/invoices/export.test.ts\n  Expected status 200, received 400 when `endDate` is omitted",
	nextSteps: "Make `endDate` default to today in the export route\nAdd the Export CSV button to src/components/InvoiceTable.tsx\nRe-run the full test suite and typecheck",
	constraints: "Do not add new dependencies\nKeep existing invoice query pagination unchanged\nDo not commit or push changes until I review the diff",
	inspectGitFirst: true,
};

export const EMPTY_HANDOFF: HandoffInput = {
	target: "any",
	goal: "",
	branch: "",
	worktreePath: "",
	done: "",
	filesTouched: "",
	failingTests: "",
	nextSteps: "",
	constraints: "",
	inspectGitFirst: true,
};

function toBullets(raw: string): string[] {
	return raw
		.split(/\r?\n/)
		.map((line) => line.replace(/^\s*[-*•]\s*/, "").trim())
		.filter(Boolean);
}

const TARGET_LABEL: Record<HandoffTarget, string> = {
	any: "another coding agent",
	"claude-code": "Claude Code",
	codex: "Codex",
	cursor: "Cursor / Grok Build",
};

export function generateHandoffPrompt(input: HandoffInput): { prompt: string; charCount: number; wordCount: number } {
	const sections: string[] = [];

	const intro =
		input.target === "any"
			? "You are picking up an in-progress coding task from another agent session. Treat the working tree on disk as the source of truth."
			: `You are picking up an in-progress coding task in ${TARGET_LABEL[input.target]} from another agent session. Treat the working tree on disk as the source of truth.`;
	sections.push(intro);

	if (input.goal.trim()) {
		sections.push(`## Goal\n${input.goal.trim()}`);
	}

	const repoLines: string[] = [];
	if (input.branch.trim()) repoLines.push(`- Branch: \`${input.branch.trim()}\``);
	if (input.worktreePath.trim()) repoLines.push(`- Working directory: \`${input.worktreePath.trim()}\``);
	if (repoLines.length > 0) {
		sections.push(`## Workspace\n${repoLines.join("\n")}`);
	}

	const doneItems = toBullets(input.done);
	if (doneItems.length > 0) {
		sections.push(`## Done so far\n${doneItems.map((item) => `- ${item}`).join("\n")}`);
	}

	const files = toBullets(input.filesTouched);
	if (files.length > 0) {
		sections.push(`## Files touched\n${files.map((file) => `- \`${file}\``).join("\n")}`);
	}

	if (input.failingTests.trim()) {
		sections.push(`## Failing tests or open errors\n\`\`\`text\n${input.failingTests.trim()}\n\`\`\``);
	}

	const nextItems = toBullets(input.nextSteps);
	if (nextItems.length > 0) {
		sections.push(`## Next steps\n${nextItems.map((item, i) => `${i + 1}. ${item}`).join("\n")}`);
	}

	const constraintItems = toBullets(input.constraints);
	if (constraintItems.length > 0) {
		sections.push(`## Constraints\n${constraintItems.map((item) => `- ${item}`).join("\n")}`);
	}

	if (input.inspectGitFirst) {
		sections.push(
			"## Before editing\nRun `git status` and `git diff --stat` to verify the current state of the files above, then continue from the first remaining step.",
		);
	}

	const prompt = sections.join("\n\n");
	const words = prompt.trim() ? prompt.trim().split(/\s+/).length : 0;
	return { prompt, charCount: prompt.length, wordCount: words };
}

/**
 * Generates concise AGENTS.md and optional CLAUDE.md files for a repository.
 * CLAUDE.md uses Anthropic's documented `@AGENTS.md` import syntax when enabled.
 * Everything runs in the browser; nothing is sent anywhere.
 */

export type ClaudeMdMode = "import" | "agents-only";

export interface AgentsMdInput {
	projectName: string;
	overview: string;
	installCmd: string;
	devCmd: string;
	buildCmd: string;
	testCmd: string;
	lintCmd: string;
	layout: string;
	conventions: string;
	alwaysDo: string;
	neverDo: string;
	claudeMode: ClaudeMdMode;
	claudeNotes: string;
}

export interface GeneratedInstructionFiles {
	agentsMd: string;
	claudeMd: string | null;
	agentsLineCount: number;
}

export const SAMPLE_AGENTS_MD: AgentsMdInput = {
	projectName: "Acme Web",
	overview: "TypeScript monorepo with a Next.js frontend in apps/web and a Hono API in apps/api, backed by Postgres and Drizzle.",
	installCmd: "pnpm install",
	devCmd: "pnpm dev",
	buildCmd: "pnpm build",
	testCmd: "pnpm test",
	lintCmd: "pnpm lint && pnpm typecheck",
	layout: "apps/web — Next.js app router frontend\napps/api — Hono HTTP API and Drizzle schema\npackages/shared — Shared types and validation schemas",
	conventions: "Use strict TypeScript; avoid `any` and type assertions\nKeep database queries inside apps/api/src/db/queries/\nCo-locate Vitest unit tests beside source files as `*.test.ts`",
	alwaysDo: "Run the relevant test file and typecheck after editing code\nUpdate Zod schemas in packages/shared when API payloads change",
	neverDo: "Never commit `.env` files, API keys, or production database URLs\nNever edit generated migration files in `apps/api/drizzle/` by hand",
	claudeMode: "import",
	claudeNotes: "Use plan mode before changing authentication or billing code under `apps/api/src/billing/`.",
};

function linesOf(raw: string): string[] {
	return raw
		.split(/\r?\n/)
		.map((l) => l.replace(/^\s*[-*•]\s*/, "").trim())
		.filter(Boolean);
}

export function generateInstructionFiles(input: AgentsMdInput): GeneratedInstructionFiles {
	const sections: string[] = [];
	const heading = input.projectName.trim() ? `# ${input.projectName.trim()}` : "# Project instructions";
	sections.push(heading);

	if (input.overview.trim()) {
		sections.push(input.overview.trim());
	}

	const cmds: [string, string][] = [
		["Install", input.installCmd.trim()],
		["Dev server", input.devCmd.trim()],
		["Build", input.buildCmd.trim()],
		["Test", input.testCmd.trim()],
		["Lint / typecheck", input.lintCmd.trim()],
	].filter((pair): pair is [string, string] => pair[1].length > 0);

	if (cmds.length > 0) {
		sections.push(`## Commands\n${cmds.map(([label, cmd]) => `- ${label}: \`${cmd}\``).join("\n")}`);
	}

	const layoutItems = linesOf(input.layout);
	if (layoutItems.length > 0) {
		sections.push(`## Project layout\n${layoutItems.map((item) => `- ${item}`).join("\n")}`);
	}

	const conventionItems = linesOf(input.conventions);
	if (conventionItems.length > 0) {
		sections.push(`## Code style and conventions\n${conventionItems.map((item) => `- ${item}`).join("\n")}`);
	}

	const doItems = linesOf(input.alwaysDo);
	const dontItems = linesOf(input.neverDo);
	if (doItems.length > 0 || dontItems.length > 0) {
		const parts: string[] = ["## Guardrails"];
		if (doItems.length > 0) {
			parts.push("### Do\n" + doItems.map((item) => `- ${item}`).join("\n"));
		}
		if (dontItems.length > 0) {
			parts.push("### Don't\n" + dontItems.map((item) => `- ${item}`).join("\n"));
		}
		sections.push(parts.join("\n\n"));
	}

	const agentsMd = `${sections.join("\n\n")}\n`;
	const agentsLineCount = agentsMd.trim().split("\n").length;

	let claudeMd: string | null = null;
	if (input.claudeMode === "import") {
		const claudeParts = ["@AGENTS.md"];
		const extra = linesOf(input.claudeNotes);
		if (extra.length > 0) {
			claudeParts.push("## Claude Code\n" + extra.map((item) => `- ${item}`).join("\n"));
		}
		claudeMd = `${claudeParts.join("\n\n")}\n`;
	}

	return { agentsMd, claudeMd, agentsLineCount };
}

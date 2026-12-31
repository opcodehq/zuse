import { describe, expect, it } from "vitest";
import { generateInstructionFiles, SAMPLE_AGENTS_MD } from "./agents-md-generator";

describe("agents-md-generator", () => {
	it("generates AGENTS.md and a CLAUDE.md that imports @AGENTS.md", () => {
		const result = generateInstructionFiles(SAMPLE_AGENTS_MD);
		expect(result.agentsMd).toContain("# Acme Web");
		expect(result.agentsMd).toContain("- Test: `pnpm test`");
		expect(result.agentsMd).toContain("## Project layout");
		expect(result.agentsMd).toContain("## Code style and conventions");
		expect(result.agentsMd).toContain("### Do");
		expect(result.agentsMd).toContain("### Don't");
		expect(result.claudeMd).toBe(
			"@AGENTS.md\n\n## Claude Code\n- Use plan mode before changing authentication or billing code under `apps/api/src/billing/`.\n",
		);
	});

	it("returns null for claudeMd in agents-only mode", () => {
		const result = generateInstructionFiles({ ...SAMPLE_AGENTS_MD, claudeMode: "agents-only" });
		expect(result.claudeMd).toBeNull();
	});

	it("generates a bare @AGENTS.md CLAUDE.md when claudeNotes is empty", () => {
		const result = generateInstructionFiles({ ...SAMPLE_AGENTS_MD, claudeMode: "import", claudeNotes: "" });
		expect(result.claudeMd).toBe("@AGENTS.md\n");
	});
});

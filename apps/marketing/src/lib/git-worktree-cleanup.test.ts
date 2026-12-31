import { describe, expect, it } from "vitest";
import {
	defaultSelectedIds,
	generateCleanupCommands,
	parseMergedBranches,
	parseWorktreeList,
	SAMPLE_MERGED_BRANCHES,
	SAMPLE_WORKTREE_LIST,
} from "./git-worktree-cleanup";

describe("git-worktree-cleanup", () => {
	it("parses standard git worktree list output including detached and prunable entries", () => {
		const { worktrees, unparsedLines } = parseWorktreeList(SAMPLE_WORKTREE_LIST);
		expect(unparsedLines).toEqual([]);
		expect(worktrees).toHaveLength(5);
		expect(worktrees[0]).toMatchObject({ path: "/Users/dev/acme", branch: "main", isMain: true });
		expect(worktrees[1]).toMatchObject({ path: "/Users/dev/acme-auth-fix", branch: "feat/auth-fix", isMain: false });
		expect(worktrees[3]).toMatchObject({ path: "/Users/dev/acme-spike", branch: null, detached: true });
		expect(worktrees[4]).toMatchObject({ path: "/Users/dev/acme-old-agent", branch: "agent/cleanup-logs", prunable: true });
	});

	it("parses git worktree list --porcelain output", () => {
		const porcelain = `worktree /repo/main
HEAD 1111111111111111111111111111111111111111
branch refs/heads/main

worktree /repo/agent 1
HEAD 2222222222222222222222222222222222222222
branch refs/heads/feat/login
locked waiting on review

worktree /repo/agent-2
HEAD 3333333333333333333333333333333333333333
detached
prunable gitdir file points to non-existent location`;

		const { worktrees } = parseWorktreeList(porcelain);
		expect(worktrees).toHaveLength(3);
		expect(worktrees[0]).toMatchObject({ isMain: true, branch: "main" });
		expect(worktrees[1]).toMatchObject({ path: "/repo/agent 1", branch: "feat/login", locked: true, lockReason: "waiting on review" });
		expect(worktrees[2]).toMatchObject({ path: "/repo/agent-2", detached: true, prunable: true });
	});

	it("parses git branch --merged output with * and + markers", () => {
		const merged = parseMergedBranches(SAMPLE_MERGED_BRANCHES);
		expect(merged.has("main")).toBe(true);
		expect(merged.has("feat/auth-fix")).toBe(true);
		expect(merged.has("agent/cleanup-logs")).toBe(true);
		expect(merged.has("feat/csv-export")).toBe(false);
	});

	it("selects only merged and prunable linked worktrees when merged branches are provided", () => {
		const { worktrees } = parseWorktreeList(SAMPLE_WORKTREE_LIST);
		const merged = parseMergedBranches(SAMPLE_MERGED_BRANCHES);
		const selected = defaultSelectedIds(worktrees, merged);
		expect(selected.has(worktrees[0].id)).toBe(false); // main never selected
		expect(selected.has(worktrees[1].id)).toBe(true); // feat/auth-fix merged
		expect(selected.has(worktrees[2].id)).toBe(false); // feat/csv-export not merged
		expect(selected.has(worktrees[4].id)).toBe(true); // prunable
	});

	it("never emits --force or git branch -D and quotes paths with spaces", () => {
		const { worktrees } = parseWorktreeList(`/repo/main a1b2c3d [main]\n/repo/my agent d4e5f6a [feat/a]\n/repo/locked-wt 9999999 [feat/b] locked`);
		const allIds = new Set(worktrees.map((w) => w.id));
		const result = generateCleanupCommands({
			worktrees,
			selectedIds: allIds,
			deleteBranches: true,
			runPrune: true,
		});

		expect(result.dryRun).toContain("git -C '/repo/my agent' status --short");
		expect(result.dryRun).toContain("git worktree prune --dry-run -v");
		expect(result.cleanup).toContain("git worktree remove '/repo/my agent'");
		expect(result.cleanup).toContain("git branch -d feat/a");
		expect(result.cleanup).not.toContain("--force");
		expect(result.cleanup).not.toContain(" -f");
		expect(result.cleanup).not.toContain(" -D");
		expect(result.cleanup).not.toContain("locked-wt");
		expect(result.warnings.some((w) => w.includes("locked"))).toBe(true);
	});
});

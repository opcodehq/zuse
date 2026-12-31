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

describe("git-worktree-cleanup fixes", () => {
	it("parses real `git worktree list -v` output with locked and prunable reasons on continuation lines", async () => {
		const { execFileSync } = await import("node:child_process");
		const { mkdtempSync, rmSync } = await import("node:fs");
		const { tmpdir } = await import("node:os");
		const { join } = await import("node:path");
		const dir = mkdtempSync(join(tmpdir(), "wt-cleanup-"));
		const git = (args: string[], cwd = dir) =>
			execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...args], { cwd, encoding: "utf8" });
		try {
			const repo = join(dir, "repo");
			git(["init", "-q", repo], dir);
			git(["commit", "-q", "--allow-empty", "-m", "init"], repo);
			git(["worktree", "add", "-q", join(dir, "wt-locked"), "-b", "feat/locked"], repo);
			git(["worktree", "add", "-q", join(dir, "wt-gone"), "-b", "feat/gone"], repo);
			git(["worktree", "lock", "--reason", "on usb drive", join(dir, "wt-locked")], repo);
			rmSync(join(dir, "wt-gone"), { recursive: true, force: true });
			const verbose = git(["worktree", "list", "-v"], repo);
			expect(verbose).toMatch(/^\tlocked: on usb drive$/m);
			expect(verbose).toMatch(/^\tprunable: /m);

			const { worktrees, unparsedLines } = parseWorktreeList(verbose);
			expect(unparsedLines).toEqual([]);
			expect(worktrees).toHaveLength(3);
			const locked = worktrees.find((w) => w.branch === "feat/locked");
			const gone = worktrees.find((w) => w.branch === "feat/gone");
			expect(locked).toMatchObject({ locked: true, lockReason: "on usb drive" });
			expect(gone).toMatchObject({ prunable: true });
			expect(gone?.pruneReason).toMatch(/non-existent/);

			const selected = defaultSelectedIds(worktrees, new Set());
			expect(selected.has(locked!.id)).toBe(false);
			const result = generateCleanupCommands({
				worktrees,
				selectedIds: new Set(worktrees.map((w) => w.id)),
				deleteBranches: true,
				runPrune: true,
			});
			expect(result.cleanup).not.toContain("wt-locked");
			expect(result.dryRun).not.toContain("wt-gone");
			expect(result.warnings.some((w) => w.includes("locked"))).toBe(true);
		} finally {
			rmSync(dir, { recursive: true, force: true });
		}
	});

	it("keeps an indented locked/prunable line without a previous entry as unparsed", () => {
		const { worktrees, unparsedLines } = parseWorktreeList("\tlocked: orphan\n/repo a1b2c3d [main]");
			expect(worktrees).toHaveLength(1);
			expect(unparsedLines).toEqual(["locked: orphan"]);
	});

	it("emits git worktree prune before git branch -d so prunable branches can be deleted", () => {
		const { worktrees } = parseWorktreeList(
			"/repo a1b2c3d [main]\n/repo-auth d4e5f6a [feat/auth]\n/repo-gone 5566778 [feat/gone] prunable",
		);
		const result = generateCleanupCommands({
			worktrees,
			selectedIds: new Set(worktrees.map((w) => w.id)),
			deleteBranches: true,
			runPrune: true,
		});
		const lines = result.cleanup.split("\n");
		const removeIdx = lines.indexOf("git worktree remove /repo-auth");
		const pruneIdx = lines.indexOf("git worktree prune");
		const branchIdx = lines.indexOf("git branch -d feat/gone");
		expect(removeIdx).toBeGreaterThanOrEqual(0);
		expect(pruneIdx).toBeGreaterThan(removeIdx);
		expect(branchIdx).toBeGreaterThan(pruneIdx);
	});
});

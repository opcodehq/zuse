import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
	branchNameError,
	DEFAULT_OPTIONS,
	generateWorktreeCommands,
	numberedBranches,
	shellQuote,
} from "./git-worktree-commands";

const git = (cwd: string, ...args: string[]) =>
	execFileSync("git", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });

function makeRepo() {
	const root = mkdtempSync(join(tmpdir(), "zuse-worktree-"));
	const repo = join(root, "repo");
	mkdirSync(repo);
	git(repo, "init", "-q", "-b", "main");
	git(repo, "config", "user.email", "test@example.com");
	git(repo, "config", "user.name", "Test");
	writeFileSync(join(repo, "README.md"), "hello\n");
	writeFileSync(join(repo, ".gitignore"), ".env\n");
	git(repo, "add", ".");
	git(repo, "commit", "-q", "-m", "init");
	writeFileSync(join(repo, ".env"), "LOCAL=1\n");
	return { root, repo };
}

const run = (script: string, cwd: string) =>
	spawnSync("bash", ["-euo", "pipefail", "-c", script], { cwd, encoding: "utf8" });

const worktrees = (repo: string) =>
	git(repo, "worktree", "list", "--porcelain")
		.split("\n")
		.filter((l) => l.startsWith("branch "))
		.map((l) => l.replace("branch refs/heads/", ""));

const branches = (repo: string) =>
	git(repo, "branch", "--format=%(refname:short)").trim().split("\n");

describe("shell quoting", () => {
	it("leaves plain words alone and quotes everything else", () => {
		expect(shellQuote("agent-1")).toBe("agent-1");
		expect(shellQuote("../repo-agent-1")).toBe("../repo-agent-1");
		expect(shellQuote("my folder")).toBe("'my folder'");
		expect(shellQuote("a'b")).toBe("'a'\\''b'");
		expect(shellQuote("$(touch pwned)")).toBe("'$(touch pwned)'");
		expect(shellQuote("-rf")).toBe("'-rf'");
	});

	it("round-trips awkward values through bash", () => {
		for (const value of ["a b", "it's", '$HOME `x` "q" \\ ;', "*", "~"]) {
			const out = execFileSync("bash", ["-c", `printf %s ${shellQuote(value)}`], { encoding: "utf8" });
			expect(out).toBe(value);
		}
	});
});

describe("branch name validation", () => {
	const candidates = [
		"agent-1", "feature/login", "a.b", "release/1.2", "-bad", "has space", "a..b", "a@{1", "x.lock",
		"a/.b", ".dot", "end.", "end/", "/start", "a//b", "@", "ti~lde", "q?", "br[ack", "back\\slash", "colon:x", "star*", "ok_name", "ünï", "a.lock/b",
	];
	it("agrees with git check-ref-format --branch", () => {
		for (const name of candidates) {
			const gitOk = spawnSync("git", ["check-ref-format", "--branch", name]).status === 0;
			expect(branchNameError(name) === null, name).toBe(gitOk);
		}
	});
});

describe("command generation", () => {
	it("creates numbered branches", () => {
		expect(numberedBranches("agent-", 3)).toEqual(["agent-1", "agent-2", "agent-3"]);
		expect(numberedBranches("agent-", 99)).toHaveLength(20);
	});

	it("writes create and cleanup commands for new branches", () => {
		const result = generateWorktreeCommands({
			...DEFAULT_OPTIONS,
			copyFile: ".env",
			install: "bun",
		});
		expect(result.errors).toEqual([]);
		expect(result.create).toContain("git worktree add -b agent-1 ../agent-1 main");
		expect(result.create).toContain("[ -f .env ] && cp .env ../agent-1/.env");
		expect(result.create).toContain("(cd ../agent-1 && bun install)");
		expect(result.cleanup).toContain("git worktree remove ../agent-1");
		expect(result.cleanup).toContain("git branch -d agent-1");
		expect(result.cleanup).not.toMatch(/--force| -f\b|branch -D|rm -rf/);
	});

	it("checks out existing branches and keeps them on cleanup", () => {
		const result = generateWorktreeCommands({
			...DEFAULT_OPTIONS,
			mode: "existing",
			branches: ["feature/login"],
		});
		expect(result.create).toContain("git worktree add ../feature-login feature/login");
		expect(result.cleanup).toContain("git worktree remove ../feature-login");
		expect(result.cleanup).not.toContain("git branch -d");
	});

	it("reports invalid input instead of commands", () => {
		const result = generateWorktreeCommands({
			...DEFAULT_OPTIONS,
			branches: ["a b", "a b", "main"],
			base: "main",
		});
		expect(result.errors.length).toBeGreaterThan(1);
		expect(result.create).toBe("");
	});

	it("catches folder collisions between slashed and dashed names", () => {
		const result = generateWorktreeCommands({ ...DEFAULT_OPTIONS, branches: ["a/b", "a-b"] });
		expect(result.errors.join(" ")).toContain("both use the folder");
	});
});

describe("generated commands against a real repository", () => {
	it("creates worktrees with setup steps, then cleans them up safely", () => {
		const { root, repo } = makeRepo();
		try {
			const options = {
				...DEFAULT_OPTIONS,
				branches: ["agent-1", "feature/login", "fix+login@2"],
				folder: "../my worktrees",
				copyFile: ".env",
			};
			const plan = generateWorktreeCommands(options);
			expect(plan.errors).toEqual([]);
			const created = run(plan.create, repo);
			expect(created.stderr).not.toContain("fatal");
			expect(created.status).toBe(0);
			expect(worktrees(repo)).toEqual(expect.arrayContaining(["agent-1", "feature/login", "fix+login@2"]));
			expect(readFileSync(join(root, "my worktrees", "feature-login", ".env"), "utf8")).toBe("LOCAL=1\n");
			expect(readFileSync(join(root, "my worktrees", "fix+login@2", "README.md"), "utf8")).toBe("hello\n");

			const cleaned = run(plan.cleanup, repo);
			expect(cleaned.status).toBe(0);
			expect(worktrees(repo)).toEqual(["main"]);
			expect(branches(repo)).toEqual(["main"]);
			expect(existsSync(join(root, "my worktrees", "agent-1"))).toBe(false);
		} finally {
			rmSync(root, { recursive: true, force: true });
		}
	});

	it("refuses to remove a worktree with uncommitted changes", () => {
		const { root, repo } = makeRepo();
		try {
			const plan = generateWorktreeCommands({ ...DEFAULT_OPTIONS, branches: ["agent-1"] });
			expect(run(plan.create, repo).status).toBe(0);
			writeFileSync(join(root, "agent-1", "wip.txt"), "not committed\n");
			const cleaned = run(plan.cleanup, repo);
			expect(cleaned.status).not.toBe(0);
			expect(existsSync(join(root, "agent-1", "wip.txt"))).toBe(true);
			expect(branches(repo)).toContain("agent-1");
		} finally {
			rmSync(root, { recursive: true, force: true });
		}
	});

	it("keeps an unmerged branch and reports it", () => {
		const { root, repo } = makeRepo();
		try {
			const plan = generateWorktreeCommands({ ...DEFAULT_OPTIONS, branches: ["agent-1"] });
			expect(run(plan.create, repo).status).toBe(0);
			writeFileSync(join(root, "agent-1", "new.txt"), "work\n");
			git(join(root, "agent-1"), "add", ".");
			git(join(root, "agent-1"), "commit", "-q", "-m", "agent work");
			const cleaned = run(plan.cleanup, repo);
			expect(cleaned.status).not.toBe(0);
			expect(cleaned.stderr).toContain("not fully merged");
			expect(branches(repo)).toContain("agent-1");
			expect(existsSync(join(root, "agent-1"))).toBe(false);
		} finally {
			rmSync(root, { recursive: true, force: true });
		}
	});

	it("checks out existing branches and leaves them in place", () => {
		const { root, repo } = makeRepo();
		try {
			git(repo, "branch", "review-a");
			git(repo, "branch", "review-b");
			const plan = generateWorktreeCommands({
				...DEFAULT_OPTIONS,
				mode: "existing",
				branches: ["review-a", "review-b"],
				folder: ".worktrees",
			});
			expect(run(plan.create, repo).status).toBe(0);
			expect(worktrees(repo)).toEqual(expect.arrayContaining(["review-a", "review-b"]));
			expect(run(plan.cleanup, repo).status).toBe(0);
			expect(worktrees(repo)).toEqual(["main"]);
			expect(branches(repo)).toEqual(["main", "review-a", "review-b"]);
		} finally {
			rmSync(root, { recursive: true, force: true });
		}
	});

	it("does not run injected shell code from names", () => {
		const { root, repo } = makeRepo();
		try {
			// Branch names can't hold these characters, but folder and file inputs can.
			const plan = generateWorktreeCommands({
				...DEFAULT_OPTIONS,
				branches: ["agent-1"],
				folder: "../$(touch pwned) dir",
				copyFile: ".env",
			});
			expect(plan.errors).toEqual([]);
			expect(run(plan.create, repo).status).toBe(0);
			expect(existsSync(join(repo, "pwned"))).toBe(false);
			expect(existsSync(join(root, "$(touch pwned) dir", "agent-1", ".env"))).toBe(true);
		} finally {
			rmSync(root, { recursive: true, force: true });
		}
	});
});

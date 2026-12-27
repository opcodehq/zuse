/**
 * Builds the shell commands for the Git worktree generator.
 * Everything runs in the browser; nothing is sent anywhere.
 */

export type BranchMode = "new" | "existing";
export type InstallCommand = "none" | "bun" | "npm" | "pnpm" | "yarn";

export interface WorktreeOptions {
	/** Branch, tag or commit the new worktrees start from. */
	base: string;
	mode: BranchMode;
	/** Branch names, one per worktree. */
	branches: string[];
	/** Folder that holds the worktrees, relative to the repository root (or absolute). */
	folder: string;
	/** Copy this ignored file into each new worktree, if it exists. Empty to skip. */
	copyFile: string;
	install: InstallCommand;
}

export interface WorktreePlan {
	branch: string;
	path: string;
}

export interface GeneratedCommands {
	errors: string[];
	warnings: string[];
	plans: WorktreePlan[];
	create: string;
	cleanup: string;
}

export const MAX_WORKTREES = 20;

export const INSTALL_COMMANDS: Record<Exclude<InstallCommand, "none">, string> = {
	bun: "bun install",
	npm: "npm install",
	pnpm: "pnpm install",
	yarn: "yarn install",
};

export const DEFAULT_OPTIONS: WorktreeOptions = {
	base: "main",
	mode: "new",
	branches: ["agent-1", "agent-2", "agent-3"],
	folder: "..",
	copyFile: "",
	install: "none",
};

/** Branch names made from a prefix and a count, e.g. agent-1 … agent-4. */
export function numberedBranches(prefix: string, count: number): string[] {
	const n = Math.max(0, Math.min(MAX_WORKTREES, Math.floor(count) || 0));
	return Array.from({ length: n }, (_, i) => `${prefix}${i + 1}`);
}

const SAFE_WORD = /^[A-Za-z0-9_@%+=:,./-]+$/;

/** Quote a value for POSIX shells (bash, zsh, sh) unless it is plainly safe. */
export function shellQuote(value: string): string {
	if (value !== "" && SAFE_WORD.test(value) && !value.startsWith("-")) return value;
	return `'${value.replace(/'/g, "'\\''")}'`;
}

/**
 * Check a branch name the way `git check-ref-format --branch` does.
 * Returns an error message, or null when the name is valid.
 */
export function branchNameError(name: string): string | null {
	if (name === "") return "Branch names can't be empty.";
	if (name.startsWith("-")) return `'${name}' can't start with a dash.`;
	if (/[\s~^:?*[\\]/.test(name) || /[\x00-\x1f\x7f]/.test(name))
		return `'${name}' contains a character Git doesn't allow in branch names (space, ~, ^, :, ?, *, [ or \\).`;
	if (name.includes("..")) return `'${name}' can't contain '..'.`;
	if (name.includes("@{")) return `'${name}' can't contain '@{'.`;
	if (name.includes("//")) return `'${name}' can't contain '//'.`;
	if (name.startsWith("/") || name.endsWith("/")) return `'${name}' can't start or end with '/'.`;
	if (name.endsWith(".")) return `'${name}' can't end with a dot.`;
	for (const part of name.split("/")) {
		if (part.startsWith(".")) return `'${name}': no part of a branch name can start with a dot.`;
		if (part.endsWith(".lock")) return `'${name}': no part of a branch name can end with '.lock'.`;
	}
	return null;
}

/** Check a base revision: a branch, tag, remote branch or commit. */
export function baseError(base: string): string | null {
	const value = base.trim();
	if (value === "") return "Enter the branch to start from, for example main.";
	if (value.startsWith("-")) return "The base can't start with a dash.";
	if (/[\s~^:?*[\\]/.test(value) || /[\x00-\x1f\x7f]/.test(value))
		return "The base contains a character Git doesn't allow in a branch or tag name.";
	if (value.includes("..") || value.includes("@{") || value.includes("//"))
		return "The base isn't a valid branch, tag or commit.";
	return null;
}

function folderError(folder: string): string | null {
	if (/[\x00-\x1f\x7f]/.test(folder)) return "The folder can't contain line breaks or control characters.";
	return null;
}

function copyFileError(file: string): string | null {
	if (file === "") return null;
	if (/[\x00-\x1f\x7f]/.test(file)) return "The file name can't contain line breaks.";
	if (file.startsWith("-")) return "The file name can't start with a dash.";
	if (file.startsWith("/") || file.split("/").includes(".."))
		return "Use a path inside the repository, such as .env or apps/web/.env.local.";
	if (file.endsWith("/")) return "Enter a file, not a folder.";
	return null;
}

/** Turn a branch name into a folder name: slashes become dashes. */
export function folderNameFor(branch: string): string {
	return branch.replace(/\//g, "-");
}

function joinPath(folder: string, name: string): string {
	const dir = folder.trim().replace(/\/+$/, "");
	if (dir === "" || dir === ".") return `./${name}`;
	if (dir === "/") return `/${name}`;
	return `${dir}/${name}`;
}

export function generateWorktreeCommands(options: WorktreeOptions): GeneratedCommands {
	const errors: string[] = [];
	const warnings: string[] = [];
	const base = options.base.trim();
	const branches = options.branches.map((b) => b.trim()).filter((b) => b !== "");
	const copyFile = options.copyFile.trim();

	const baseProblem = baseError(base);
	if (baseProblem) errors.push(baseProblem);
	if (branches.length === 0) errors.push("Add at least one branch name.");
	if (branches.length > MAX_WORKTREES)
		errors.push(`Use at most ${MAX_WORKTREES} worktrees at a time.`);
	for (const branch of branches) {
		const problem = branchNameError(branch);
		if (problem) errors.push(problem);
	}
	const seen = new Set<string>();
	for (const branch of branches) {
		if (seen.has(branch)) errors.push(`'${branch}' is listed twice. Each worktree needs its own branch.`);
		seen.add(branch);
	}
	if (options.mode === "new" && branches.includes(base))
		errors.push(`'${base}' is the base branch, and Git can't check out one branch in two worktrees.`);
	const folderProblem = folderError(options.folder);
	if (folderProblem) errors.push(folderProblem);
	const copyProblem = copyFileError(copyFile);
	if (copyProblem) errors.push(copyProblem);

	const plans: WorktreePlan[] = branches.map((branch) => ({
		branch,
		path: joinPath(options.folder, folderNameFor(branch)),
	}));
	const paths = new Map<string, string>();
	for (const plan of plans) {
		const other = paths.get(plan.path);
		if (other !== undefined && other !== plan.branch)
			errors.push(`'${other}' and '${plan.branch}' would both use the folder ${plan.path}. Rename one of them.`);
		paths.set(plan.path, plan.branch);
	}
	if (plans.some((p) => p.branch.includes("/")))
		warnings.push("Branch names with '/' become folder names with '-', so feature/login goes in a folder named feature-login.");
	if (options.folder.trim().startsWith("~"))
		warnings.push("The ~ is quoted, so the shell won't expand it. Use $HOME/… or an absolute path instead.");

	if (errors.length > 0) return { errors, warnings, plans: [], create: "", cleanup: "" };

	const dir = options.folder.trim().replace(/\/+$/, "");
	const createLines: string[] = ["# Run from the root of your repository"];
	if (dir !== "" && dir !== "." && dir !== "..") createLines.push(`mkdir -p ${shellQuote(dir)}`);
	for (const plan of plans) {
		const path = shellQuote(plan.path);
		const branch = shellQuote(plan.branch);
		createLines.push(
			options.mode === "new"
				? `git worktree add -b ${branch} ${path} ${shellQuote(base)}`
				: `git worktree add ${path} ${branch}`,
		);
		if (copyFile !== "") {
			const file = shellQuote(copyFile);
			const target = shellQuote(`${plan.path}/${copyFile}`);
			if (copyFile.includes("/"))
				createLines.push(`[ -f ${file} ] && mkdir -p ${shellQuote(`${plan.path}/${copyFile.slice(0, copyFile.lastIndexOf("/"))}`)} && cp ${file} ${target}`);
			else createLines.push(`[ -f ${file} ] && cp ${file} ${target}`);
		}
		if (options.install !== "none")
			createLines.push(`(cd ${path} && ${INSTALL_COMMANDS[options.install]})`);
	}

	const cleanupLines: string[] = [
		"# Run from the main checkout, not from inside a worktree you are removing",
		"git worktree list",
	];
	for (const plan of plans) {
		cleanupLines.push(`git -C ${shellQuote(plan.path)} status --short   # review anything left before removing`);
	}
	for (const plan of plans) {
		cleanupLines.push(`git worktree remove ${shellQuote(plan.path)}`);
		if (options.mode === "new") cleanupLines.push(`git branch -d ${shellQuote(plan.branch)}`);
	}
	cleanupLines.push("git worktree prune");

	return {
		errors,
		warnings,
		plans,
		create: createLines.join("\n"),
		cleanup: cleanupLines.join("\n"),
	};
}

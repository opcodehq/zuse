import { shellQuote } from "./git-worktree-commands";

/**
 * Parses `git worktree list` (default, `-v`, or `--porcelain`) and optional
 * `git branch --merged` output, then builds dry-run and safe cleanup commands.
 * Everything runs in the browser; nothing is sent anywhere.
 */

export interface ParsedWorktree {
	id: string;
	path: string;
	head: string | null;
	branch: string | null;
	detached: boolean;
	bare: boolean;
	locked: boolean;
	lockReason?: string;
	prunable: boolean;
	pruneReason?: string;
	/** First entry in `git worktree list` is always the main worktree. */
	isMain: boolean;
}

export interface CleanupCommandResult {
	dryRun: string;
	cleanup: string;
	warnings: string[];
	selectedCount: number;
}

export const SAMPLE_WORKTREE_LIST = `/Users/dev/acme                a1b2c3d [main]
/Users/dev/acme-auth-fix       d4e5f6a [feat/auth-fix]
/Users/dev/acme-csv-export     9876543 [feat/csv-export]
/Users/dev/acme-spike          1122334 (detached HEAD)
/Users/dev/acme-old-agent      5566778 [agent/cleanup-logs] prunable`;

export const SAMPLE_MERGED_BRANCHES = `* main
+ feat/auth-fix
+ agent/cleanup-logs`;

/**
 * Parse `git branch --merged` output into a Set of normalized local branch names.
 * Strips leading `*` (current branch), `+` (checked out in a linked worktree), and whitespace.
 */
export function parseMergedBranches(raw: string): Set<string> {
	const merged = new Set<string>();
	for (const line of raw.split(/\r?\n/)) {
		const cleaned = line.replace(/^[\s*+]+/, "").trim();
		if (!cleaned) continue;
		// Skip detached HEAD notes like `(HEAD detached at abc1234)`
		if (cleaned.startsWith("(") && cleaned.endsWith(")")) continue;
		// If `git branch -v --merged` was pasted, take only the first token
		const branchName = cleaned.split(/\s+/)[0];
		if (branchName) merged.add(branchName);
	}
	return merged;
}

function parsePorcelain(lines: string[]): ParsedWorktree[] {
	const entries: ParsedWorktree[] = [];
	let current: Partial<ParsedWorktree> | null = null;

	const flush = () => {
		if (!current?.path) return;
		const index = entries.length;
		entries.push({
			id: `${index}:${current.path}`,
			path: current.path,
			head: current.head ?? null,
			branch: current.branch ?? null,
			detached: Boolean(current.detached),
			bare: Boolean(current.bare),
			locked: Boolean(current.locked),
			lockReason: current.lockReason,
			prunable: Boolean(current.prunable),
			pruneReason: current.pruneReason,
			isMain: index === 0,
		});
		current = null;
	};

	for (const rawLine of lines) {
		const line = rawLine.trim();
		if (line === "") {
			flush();
			continue;
		}
		if (line.startsWith("worktree ")) {
			flush();
			current = { path: line.slice("worktree ".length).trim() };
		} else if (!current) {
			continue;
		} else if (line.startsWith("HEAD ")) {
			current.head = line.slice("HEAD ".length).trim();
		} else if (line.startsWith("branch ")) {
			const ref = line.slice("branch ".length).trim();
			current.branch = ref.startsWith("refs/heads/") ? ref.slice("refs/heads/".length) : ref;
		} else if (line === "detached") {
			current.detached = true;
		} else if (line === "bare") {
			current.bare = true;
		} else if (line === "locked" || line.startsWith("locked ")) {
			current.locked = true;
			const reason = line.slice("locked".length).trim();
			if (reason) current.lockReason = reason;
		} else if (line === "prunable" || line.startsWith("prunable ")) {
			current.prunable = true;
			const reason = line.slice("prunable".length).trim();
			if (reason) current.pruneReason = reason;
		}
	}
	flush();
	return entries;
}

function parseStandardLine(line: string, index: number): ParsedWorktree | null {
	const trimmed = line.trim();
	if (!trimmed) return null;

	// Standard formats:
	//   /path/to/repo           a1b2c3d [main]
	//   /path/to/repo           a1b2c3d (detached HEAD) locked
	//   /path/to/repo           (bare)
	//   /path with spaces/repo  a1b2c3d [feat/foo] prunable
	const bareMatch = trimmed.match(/^(.+?)\s+\(bare\)(.*)$/);
	if (bareMatch) {
		const path = bareMatch[1].trim();
		const rest = bareMatch[2].trim();
		return {
			id: `${index}:${path}`,
			path,
			head: null,
			branch: null,
			detached: false,
			bare: true,
			locked: /\blocked\b/.test(rest),
			prunable: /\bprunable\b/.test(rest),
			isMain: index === 0,
		};
	}

	const match = trimmed.match(/^(.+?)\s+([0-9a-f]{4,40})\s+(\[[^\]]+\]|\(detached HEAD\))(.*)$/i);
	if (!match) return null;

	const path = match[1].trim();
	const head = match[2];
	const refToken = match[3];
	const rest = match[4].trim();

	const detached = refToken.toLowerCase() === "(detached head)";
	const branch = detached ? null : refToken.slice(1, -1);
	const locked = /\blocked\b/.test(rest);
	const prunable = /\bprunable\b/.test(rest);

	return {
		id: `${index}:${path}`,
		path,
		head,
		branch,
		detached,
		bare: false,
		locked,
		prunable,
		isMain: index === 0,
	};
}

/**
 * Parse `git worktree list`, `git worktree list -v`, or `git worktree list --porcelain`.
 */
export function parseWorktreeList(raw: string): { worktrees: ParsedWorktree[]; unparsedLines: string[] } {
	const lines = raw.split(/\r?\n/);
	const nonEmpty = lines.map((l) => l.trim()).filter(Boolean);
	if (nonEmpty.length === 0) return { worktrees: [], unparsedLines: [] };

	if (nonEmpty.some((l) => l.startsWith("worktree "))) {
		return { worktrees: parsePorcelain(lines), unparsedLines: [] };
	}

	const worktrees: ParsedWorktree[] = [];
	const unparsedLines: string[] = [];
	for (const rawLine of lines) {
		if (!rawLine.trim()) continue;
		// `git worktree list -v` moves a `locked`/`prunable` annotation that has a
		// reason onto the next line, indented with a tab.
		const continuation = rawLine.match(/^\s+(locked|prunable)(:.*)?$/);
		if (continuation && worktrees.length > 0) {
			const previous = worktrees[worktrees.length - 1];
			const reason = continuation[2]?.slice(1).trim();
			if (continuation[1] === "locked") {
				previous.locked = true;
				if (reason) previous.lockReason = reason;
			} else {
				previous.prunable = true;
				if (reason) previous.pruneReason = reason;
			}
			continue;
		}
		const parsed = parseStandardLine(rawLine, worktrees.length);
		if (parsed) {
			worktrees.push(parsed);
		} else {
			unparsedLines.push(rawLine.trim());
		}
	}
	return { worktrees, unparsedLines };
}

/**
 * Suggest which linked worktrees should be pre-selected for cleanup.
 * Never selects the main worktree or locked worktrees.
 * If mergedBranches is non-empty, selects linked worktrees whose branch is in mergedBranches (or prunable).
 * Otherwise selects all unlocked linked worktrees.
 */
export function defaultSelectedIds(worktrees: ParsedWorktree[], mergedBranches: Set<string>): Set<string> {
	const selected = new Set<string>();
	const hasMergedFilter = mergedBranches.size > 0;
	for (const wt of worktrees) {
		if (wt.isMain || wt.bare || wt.locked) continue;
		if (hasMergedFilter) {
			if ((wt.branch && mergedBranches.has(wt.branch)) || wt.prunable) {
				selected.add(wt.id);
			}
		} else {
			selected.add(wt.id);
		}
	}
	return selected;
}

export interface CleanupOptions {
	worktrees: ParsedWorktree[];
	selectedIds: Set<string>;
	deleteBranches: boolean;
	runPrune: boolean;
	mergedBranches?: Set<string>;
}

/**
 * Build safe, non-destructive dry-run and cleanup commands.
 * Never emits `--force` or `git branch -D`.
 */
export function generateCleanupCommands(options: CleanupOptions): CleanupCommandResult {
	const { worktrees, selectedIds, deleteBranches, runPrune, mergedBranches = new Set() } = options;
	const warnings: string[] = [];

	const chosen = worktrees.filter((wt) => selectedIds.has(wt.id) && !wt.isMain && !wt.bare);
	const lockedChosen = chosen.filter((wt) => wt.locked);
	const prunableChosen = chosen.filter((wt) => wt.prunable && !wt.locked);
	const activeChosen = chosen.filter((wt) => !wt.prunable && !wt.locked);

	if (lockedChosen.length > 0) {
		warnings.push(
			`Skipped ${lockedChosen.length} locked worktree${lockedChosen.length === 1 ? "" : "s"} (${lockedChosen.map((w) => w.path).join(", ")}). Run git worktree unlock first if you mean to remove them.`,
		);
	}

	if (prunableChosen.length > 0 && !runPrune) {
		warnings.push(
			"One or more selected worktrees are marked prunable (folder already missing). Enable git worktree prune to clear their metadata.",
		);
	}

	if (activeChosen.some((wt) => wt.detached)) {
		warnings.push("Detached HEAD worktrees have no branch name, so only the worktree folder is removed.");
	}

	if (mergedBranches.size > 0) {
		const unmergedSelected = activeChosen.filter((wt) => wt.branch && !mergedBranches.has(wt.branch));
		if (unmergedSelected.length > 0) {
			warnings.push(
				`Selected branch${unmergedSelected.length === 1 ? "" : "es"} not in your merged list: ${unmergedSelected.map((w) => w.branch).join(", ")}. git branch -d will refuse to delete unmerged branches.`,
			);
		}
	}

	const hasPruneWork = runPrune && (prunableChosen.length > 0 || activeChosen.length > 0 || worktrees.some((w) => w.prunable));

	const dryRunLines: string[] = [];
	if (activeChosen.length > 0 || hasPruneWork) {
		dryRunLines.push("git worktree list");
		for (const wt of activeChosen) {
			dryRunLines.push(`git -C ${shellQuote(wt.path)} status --short`);
		}
		if (hasPruneWork) {
			dryRunLines.push("git worktree prune --dry-run -v");
		}
	}

	const cleanupLines: string[] = [];
	for (const wt of activeChosen) {
		cleanupLines.push(`git worktree remove ${shellQuote(wt.path)}`);
	}
	// Prune before deleting branches: a prunable worktree's metadata still marks
	// its branch as checked out until `git worktree prune` clears it.
	if (hasPruneWork) {
		cleanupLines.push("git worktree prune");
	}
	if (deleteBranches) {
		const seenBranches = new Set<string>();
		for (const wt of [...activeChosen, ...prunableChosen]) {
			if (wt.branch && !seenBranches.has(wt.branch)) {
				seenBranches.add(wt.branch);
				cleanupLines.push(`git branch -d ${shellQuote(wt.branch)}`);
			}
		}
	}

	return {
		dryRun: dryRunLines.join("\n"),
		cleanup: cleanupLines.join("\n"),
		warnings,
		selectedCount: activeChosen.length + prunableChosen.length,
	};
}

import { Check, Copy } from "lucide-react";
import { useEffect, useId, useMemo, useState } from "react";
import {
	defaultSelectedIds,
	generateCleanupCommands,
	parseMergedBranches,
	parseWorktreeList,
	SAMPLE_MERGED_BRANCHES,
	SAMPLE_WORKTREE_LIST,
} from "@/lib/git-worktree-cleanup";

const textareaClass =
	"border-line bg-bg text-ink placeholder:text-faint focus:border-ink w-full rounded-lg border px-3 py-2 font-mono text-[13px] leading-relaxed outline-none transition-colors";
const labelClass = "text-ink block text-sm font-medium";
const hintClass = "text-muted mt-1 text-[13px] leading-snug";

function CopyBlock({ title, note, code, emptyText }: { title: string; note: string; code: string; emptyText: string }) {
	const [copied, setCopied] = useState(false);
	async function copy() {
		if (!code) return;
		try {
			await navigator.clipboard.writeText(code);
			setCopied(true);
			setTimeout(() => setCopied(false), 1800);
		} catch {
			setCopied(false);
		}
	}
	return (
		<div className="border-line bg-surface overflow-hidden rounded-xl border">
			<div className="border-line flex items-center justify-between gap-3 border-b px-4 py-2.5">
				<div>
					<h3 className="text-ink text-[15px] font-medium">{title}</h3>
					<p className="text-muted text-[13px]">{note}</p>
				</div>
				<button
					type="button"
					onClick={copy}
					disabled={!code}
					className="border-line text-ink hover:border-ink inline-flex shrink-0 items-center gap-1.5 rounded-lg border px-3 py-1.5 text-sm transition-colors disabled:opacity-40"
				>
					{copied ? <Check size={15} aria-hidden="true" /> : <Copy size={15} aria-hidden="true" />}
					{copied ? "Copied" : "Copy"}
				</button>
			</div>
			<pre className="text-ink overflow-x-auto px-4 py-3 font-mono text-[13px] leading-relaxed" aria-live="polite">
				<code>{code || emptyText}</code>
			</pre>
		</div>
	);
}

export function WorktreeCleanupGenerator() {
	const id = useId();
	const [rawWorktrees, setRawWorktrees] = useState(SAMPLE_WORKTREE_LIST);
	const [rawMerged, setRawMerged] = useState(SAMPLE_MERGED_BRANCHES);
	const [deleteBranches, setDeleteBranches] = useState(true);
	const [runPrune, setRunPrune] = useState(true);

	const { worktrees, unparsedLines } = useMemo(() => parseWorktreeList(rawWorktrees), [rawWorktrees]);
	const mergedBranches = useMemo(() => parseMergedBranches(rawMerged), [rawMerged]);

	const [selectedIds, setSelectedIds] = useState<Set<string>>(() => defaultSelectedIds(worktrees, mergedBranches));

	useEffect(() => {
		setSelectedIds(defaultSelectedIds(worktrees, mergedBranches));
	}, [worktrees, mergedBranches]);

	const result = useMemo(
		() =>
			generateCleanupCommands({
				worktrees,
				selectedIds,
				deleteBranches,
				runPrune,
				mergedBranches,
			}),
		[worktrees, selectedIds, deleteBranches, runPrune, mergedBranches],
	);

	function toggleId(wtId: string) {
		setSelectedIds((prev) => {
			const next = new Set(prev);
			if (next.has(wtId)) next.delete(wtId);
			else next.add(wtId);
			return next;
		});
	}

	const removableWorktrees = worktrees.filter((w) => !w.isMain && !w.bare);

	return (
		<div className="border-line bg-bg-subtle grid gap-6 rounded-2xl border p-4 md:grid-cols-[minmax(0,5fr)_minmax(0,7fr)] md:p-6">
			<form className="flex flex-col gap-5" onSubmit={(e) => e.preventDefault()} aria-label="Worktree cleanup inputs">
				<div className="flex flex-wrap items-center justify-between gap-2">
					<span className="text-muted text-[13px]">Paste output from your main checkout.</span>
					<div className="flex gap-2">
						<button
							type="button"
							onClick={() => {
								setRawWorktrees(SAMPLE_WORKTREE_LIST);
								setRawMerged(SAMPLE_MERGED_BRANCHES);
							}}
							className="border-line text-ink hover:border-ink rounded-md border px-2.5 py-1 text-xs transition-colors"
						>
							Load example
						</button>
						<button
							type="button"
							onClick={() => {
								setRawWorktrees("");
								setRawMerged("");
							}}
							className="border-line text-muted hover:text-ink rounded-md border px-2.5 py-1 text-xs transition-colors"
						>
							Clear
						</button>
					</div>
				</div>

				<div>
					<label htmlFor={`${id}-wt`} className={labelClass}>
						Output of <code>git worktree list</code>
					</label>
					<textarea
						id={`${id}-wt`}
						rows={6}
						className={`${textareaClass} mt-2`}
						value={rawWorktrees}
						onChange={(e) => setRawWorktrees(e.target.value)}
						placeholder="/path/to/repo  a1b2c3d [main]"
						spellCheck={false}
					/>
					<p className={hintClass}>Works with default, <code>-v</code>, or <code>--porcelain</code> output. The first entry is kept as your main worktree.</p>
				</div>

				<div>
					<label htmlFor={`${id}-merged`} className={labelClass}>
						Optional: output of <code>git branch --merged main</code>
					</label>
					<textarea
						id={`${id}-merged`}
						rows={4}
						className={`${textareaClass} mt-2`}
						value={rawMerged}
						onChange={(e) => setRawMerged(e.target.value)}
						placeholder="* main&#10;+ feat/auth-fix"
						spellCheck={false}
					/>
					<p className={hintClass}>When provided, only linked worktrees on merged branches (plus prunable entries) are pre-selected.</p>
				</div>

				<fieldset className="flex flex-col gap-2.5">
					<legend className={labelClass}>Cleanup options</legend>
					<label className="text-ink flex items-center gap-2 text-sm">
						<input
							type="checkbox"
							checked={deleteBranches}
							onChange={(e) => setDeleteBranches(e.target.checked)}
							className="accent-ink size-4"
						/>
						Delete merged local branches with <code>git branch -d</code>
					</label>
					<label className="text-ink flex items-center gap-2 text-sm">
						<input
							type="checkbox"
							checked={runPrune}
							onChange={(e) => setRunPrune(e.target.checked)}
							className="accent-ink size-4"
						/>
						Prune stale metadata with <code>git worktree prune</code>
					</label>
				</fieldset>
			</form>

			<div className="flex min-w-0 flex-col gap-4">
				{unparsedLines.length > 0 && (
					<div role="alert" className="rounded-xl border border-amber-500/40 bg-amber-500/5 px-4 py-3 text-sm text-amber-800 dark:text-amber-300">
						Could not parse {unparsedLines.length} line{unparsedLines.length === 1 ? "" : "s"} from <code>git worktree list</code>.
					</div>
				)}

				{worktrees.length > 0 && (
					<div className="border-line bg-bg rounded-xl border p-4">
						<div className="flex items-center justify-between gap-2">
							<h3 className="text-ink text-sm font-medium">Detected worktrees ({worktrees.length})</h3>
							<span className="text-muted text-xs">{result.selectedCount} selected for cleanup</span>
						</div>
						<ul className="mt-3 space-y-2">
							{worktrees.map((wt) => {
								const disabled = wt.isMain || wt.bare || wt.locked;
								const checked = selectedIds.has(wt.id);
								const isMerged = wt.branch ? mergedBranches.has(wt.branch) : false;
								return (
									<li key={wt.id} className="border-line flex items-start justify-between gap-3 rounded-lg border px-3 py-2 text-sm">
										<label className={`flex min-w-0 flex-1 items-start gap-2.5 ${disabled ? "opacity-60" : "cursor-pointer"}`}>
											<input
												type="checkbox"
												checked={checked}
												disabled={disabled}
												onChange={() => toggleId(wt.id)}
												className="accent-ink mt-1 size-4 shrink-0"
											/>
											<span className="min-w-0 break-all">
												<span className="text-ink block font-mono text-[13px]">{wt.path}</span>
												<span className="text-muted text-xs">
													{wt.bare ? "bare repository" : wt.detached ? "detached HEAD" : wt.branch ?? "unknown branch"}
												</span>
											</span>
										</label>
										<div className="flex shrink-0 flex-wrap gap-1.5">
											{wt.isMain && <span className="border-line text-muted rounded-full border px-2 py-0.5 text-[11px]">main</span>}
											{wt.locked && <span className="rounded-full border border-amber-500/40 px-2 py-0.5 text-[11px] text-amber-700 dark:text-amber-300">locked</span>}
											{wt.prunable && <span className="border-line text-ink-2 rounded-full border px-2 py-0.5 text-[11px]">prunable</span>}
											{!wt.isMain && mergedBranches.size > 0 && isMerged && (
												<span className="rounded-full border border-emerald-500/40 px-2 py-0.5 text-[11px] text-emerald-700 dark:text-emerald-300">merged</span>
											)}
										</div>
									</li>
								);
							})}
						</ul>
						{removableWorktrees.length === 0 && (
							<p className="text-muted mt-3 text-xs">Only the main worktree is listed. There are no linked worktrees to remove.</p>
						)}
					</div>
				)}

				{result.warnings.length > 0 && (
					<ul className="border-line text-muted space-y-1 rounded-xl border px-4 py-3 text-sm">
						{result.warnings.map((w) => (
							<li key={w}>{w}</li>
						))}
					</ul>
				)}

				<CopyBlock
					title="1. Dry run and status check"
					note="Run this first to spot uncommitted or untracked files before removing anything."
					code={result.dryRun}
					emptyText="Paste `git worktree list` output and select at least one linked worktree."
				/>

				<CopyBlock
					title="2. Safe cleanup commands"
					note="Never uses --force or git branch -D. Dirty worktrees and unmerged branches are left untouched."
					code={result.cleanup}
					emptyText="Select one or more linked worktrees to generate cleanup commands."
				/>

				<p className="text-muted text-[13px]">
					Commands target bash, zsh and other POSIX shells. Nothing you paste leaves your browser.
				</p>
			</div>
		</div>
	);
}

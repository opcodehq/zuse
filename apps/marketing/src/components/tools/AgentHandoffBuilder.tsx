import { Check, Copy } from "lucide-react";
import { useId, useMemo, useState } from "react";
import {
	EMPTY_HANDOFF,
	generateHandoffPrompt,
	SAMPLE_HANDOFF,
	type HandoffInput,
	type HandoffTarget,
} from "@/lib/agent-handoff-prompt";

const inputClass =
	"border-line bg-bg text-ink placeholder:text-faint focus:border-ink w-full rounded-lg border px-3 py-2 text-[14px] outline-none transition-colors";
const textareaClass = `${inputClass} leading-relaxed`;
const labelClass = "text-ink block text-sm font-medium";

const TARGETS: { value: HandoffTarget; label: string }[] = [
	{ value: "any", label: "Any agent" },
	{ value: "claude-code", label: "Claude Code" },
	{ value: "codex", label: "Codex" },
	{ value: "cursor", label: "Cursor / Grok Build" },
];

export function AgentHandoffBuilder() {
	const id = useId();
	const [form, setForm] = useState<HandoffInput>(SAMPLE_HANDOFF);
	const [copied, setCopied] = useState(false);

	const { prompt, charCount, wordCount } = useMemo(() => generateHandoffPrompt(form), [form]);

	function update<K extends keyof HandoffInput>(key: K, value: HandoffInput[K]) {
		setForm((prev) => ({ ...prev, [key]: value }));
	}

	async function copy() {
		if (!prompt) return;
		try {
			await navigator.clipboard.writeText(prompt);
			setCopied(true);
			setTimeout(() => setCopied(false), 1800);
		} catch {
			setCopied(false);
		}
	}

	return (
		<div className="border-line bg-bg-subtle grid gap-6 rounded-2xl border p-4 md:grid-cols-[minmax(0,5fr)_minmax(0,7fr)] md:p-6">
			<form className="flex flex-col gap-4" onSubmit={(e) => e.preventDefault()} aria-label="Agent handoff details">
				<div className="flex flex-wrap items-center justify-between gap-2">
					<span className="text-muted text-[13px]">Fill in only what the next agent needs.</span>
					<div className="flex gap-2">
						<button
							type="button"
							onClick={() => setForm(SAMPLE_HANDOFF)}
							className="border-line text-ink hover:border-ink rounded-md border px-2.5 py-1 text-xs transition-colors"
						>
							Load example
						</button>
						<button
							type="button"
							onClick={() => setForm(EMPTY_HANDOFF)}
							className="border-line text-muted hover:text-ink rounded-md border px-2.5 py-1 text-xs transition-colors"
						>
							Clear
						</button>
					</div>
				</div>

				<fieldset>
					<legend className={labelClass}>Handing off to</legend>
					<div className="border-line bg-bg mt-2 inline-flex flex-wrap rounded-lg border p-0.5">
						{TARGETS.map((t) => (
							<button
								key={t.value}
								type="button"
								aria-pressed={form.target === t.value}
								onClick={() => update("target", t.value)}
								className="text-muted hover:text-ink aria-pressed:bg-bg-subtle aria-pressed:text-ink rounded-md px-2.5 py-1.5 text-xs font-medium transition-colors"
							>
								{t.label}
							</button>
						))}
					</div>
				</fieldset>

				<div>
					<label htmlFor={`${id}-goal`} className={labelClass}>
						Goal
					</label>
					<textarea
						id={`${id}-goal`}
						rows={2}
						className={`${textareaClass} mt-1.5`}
						value={form.goal}
						onChange={(e) => update("goal", e.target.value)}
						placeholder="What are you building or fixing?"
					/>
				</div>

				<div className="grid gap-3 sm:grid-cols-2">
					<div>
						<label htmlFor={`${id}-branch`} className={labelClass}>
							Current branch
						</label>
						<input
							id={`${id}-branch`}
							className={`${inputClass} mt-1.5 font-mono`}
							value={form.branch}
							onChange={(e) => update("branch", e.target.value)}
							placeholder="feat/invoice-export"
							spellCheck={false}
						/>
					</div>
					<div>
						<label htmlFor={`${id}-wt`} className={labelClass}>
							Worktree or folder
						</label>
						<input
							id={`${id}-wt`}
							className={`${inputClass} mt-1.5 font-mono`}
							value={form.worktreePath}
							onChange={(e) => update("worktreePath", e.target.value)}
							placeholder="../repo-export"
							spellCheck={false}
						/>
					</div>
				</div>

				<div>
					<label htmlFor={`${id}-done`} className={labelClass}>
						What is already done (one item per line)
					</label>
					<textarea
						id={`${id}-done`}
						rows={3}
						className={`${textareaClass} mt-1.5`}
						value={form.done}
						onChange={(e) => update("done", e.target.value)}
						placeholder="Implemented helper in src/lib/..."
					/>
				</div>

				<div>
					<label htmlFor={`${id}-files`} className={labelClass}>
						Files touched (one path per line)
					</label>
					<textarea
						id={`${id}-files`}
						rows={3}
						className={`${textareaClass} mt-1.5 font-mono text-[13px]`}
						value={form.filesTouched}
						onChange={(e) => update("filesTouched", e.target.value)}
						placeholder="src/lib/csv.ts"
						spellCheck={false}
					/>
				</div>

				<div>
					<label htmlFor={`${id}-errors`} className={labelClass}>
						Failing tests or open errors
					</label>
					<textarea
						id={`${id}-errors`}
						rows={3}
						className={`${textareaClass} mt-1.5 font-mono text-[13px]`}
						value={form.failingTests}
						onChange={(e) => update("failingTests", e.target.value)}
						placeholder="Paste the failing test name or stack trace"
						spellCheck={false}
					/>
				</div>

				<div>
					<label htmlFor={`${id}-next`} className={labelClass}>
						Next steps (in order, one per line)
					</label>
					<textarea
						id={`${id}-next`}
						rows={3}
						className={`${textareaClass} mt-1.5`}
						value={form.nextSteps}
						onChange={(e) => update("nextSteps", e.target.value)}
						placeholder="Fix the failing route test, then wire the UI button"
					/>
				</div>

				<div>
					<label htmlFor={`${id}-constraints`} className={labelClass}>
						Constraints and guardrails (one per line)
					</label>
					<textarea
						id={`${id}-constraints`}
						rows={3}
						className={`${textareaClass} mt-1.5`}
						value={form.constraints}
						onChange={(e) => update("constraints", e.target.value)}
						placeholder="Do not add dependencies; do not push"
					/>
				</div>

				<label className="text-ink flex items-center gap-2 text-sm">
					<input
						type="checkbox"
						checked={form.inspectGitFirst}
						onChange={(e) => update("inspectGitFirst", e.target.checked)}
						className="accent-ink size-4"
					/>
					Ask the new agent to run <code>git status</code> and <code>git diff --stat</code> first
				</label>
			</form>

			<div className="flex min-w-0 flex-col gap-4">
				<div className="border-line bg-surface flex flex-1 flex-col overflow-hidden rounded-xl border">
					<div className="border-line flex items-center justify-between gap-3 border-b px-4 py-2.5">
						<div>
							<h3 className="text-ink text-[15px] font-medium">Handoff prompt</h3>
							<p className="text-muted text-[13px]">
								{wordCount} words · {charCount} characters
							</p>
						</div>
						<button
							type="button"
							onClick={copy}
							disabled={!prompt}
							className="border-line text-ink hover:border-ink inline-flex shrink-0 items-center gap-1.5 rounded-lg border px-3 py-1.5 text-sm transition-colors disabled:opacity-40"
						>
							{copied ? <Check size={15} aria-hidden="true" /> : <Copy size={15} aria-hidden="true" />}
							{copied ? "Copied" : "Copy prompt"}
						</button>
					</div>
					<pre className="text-ink flex-1 overflow-x-auto whitespace-pre-wrap px-4 py-3 font-mono text-[13px] leading-relaxed" aria-live="polite">
						<code>{prompt}</code>
					</pre>
				</div>
				<p className="text-muted text-[13px]">
					Everything stays in your browser. Paste the prompt as the first message in your new agent session inside the same branch or worktree.
				</p>
			</div>
		</div>
	);
}

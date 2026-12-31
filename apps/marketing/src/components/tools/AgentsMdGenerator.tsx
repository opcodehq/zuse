import { Check, Copy, Download } from "lucide-react";
import { useId, useMemo, useState } from "react";
import {
	generateInstructionFiles,
	SAMPLE_AGENTS_MD,
	type AgentsMdInput,
	type ClaudeMdMode,
} from "@/lib/agents-md-generator";

const inputClass =
	"border-line bg-bg text-ink placeholder:text-faint focus:border-ink w-full rounded-lg border px-3 py-2 text-[14px] outline-none transition-colors";
const textareaClass = `${inputClass} leading-relaxed`;
const labelClass = "text-ink block text-sm font-medium";

function FileOutput({ filename, subtitle, content }: { filename: string; subtitle: string; content: string }) {
	const [copied, setCopied] = useState(false);

	async function copy() {
		try {
			await navigator.clipboard.writeText(content);
			setCopied(true);
			setTimeout(() => setCopied(false), 1800);
		} catch {
			setCopied(false);
		}
	}

	function download() {
		const blob = new Blob([content], { type: "text/markdown;charset=utf-8" });
		const url = URL.createObjectURL(blob);
		const a = document.createElement("a");
		a.href = url;
		a.download = filename;
		a.click();
		URL.revokeObjectURL(url);
	}

	return (
		<div className="border-line bg-surface overflow-hidden rounded-xl border">
			<div className="border-line flex flex-wrap items-center justify-between gap-3 border-b px-4 py-2.5">
				<div>
					<h3 className="text-ink font-mono text-[15px] font-medium">{filename}</h3>
					<p className="text-muted text-[13px]">{subtitle}</p>
				</div>
				<div className="flex gap-2">
					<button
						type="button"
						onClick={download}
						className="border-line text-ink hover:border-ink inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-sm transition-colors"
					>
						<Download size={14} aria-hidden="true" />
						Download
					</button>
					<button
						type="button"
						onClick={copy}
						className="border-line text-ink hover:border-ink inline-flex items-center gap-1.5 rounded-lg border px-3 py-1.5 text-sm transition-colors"
					>
						{copied ? <Check size={15} aria-hidden="true" /> : <Copy size={15} aria-hidden="true" />}
						{copied ? "Copied" : "Copy"}
					</button>
				</div>
			</div>
			<pre className="text-ink overflow-x-auto whitespace-pre-wrap px-4 py-3 font-mono text-[13px] leading-relaxed" aria-live="polite">
				<code>{content}</code>
			</pre>
		</div>
	);
}

export function AgentsMdGenerator() {
	const id = useId();
	const [form, setForm] = useState<AgentsMdInput>(SAMPLE_AGENTS_MD);

	const output = useMemo(() => generateInstructionFiles(form), [form]);

	function update<K extends keyof AgentsMdInput>(key: K, value: AgentsMdInput[K]) {
		setForm((prev) => ({ ...prev, [key]: value }));
	}

	return (
		<div className="border-line bg-bg-subtle grid gap-6 rounded-2xl border p-4 md:grid-cols-[minmax(0,5fr)_minmax(0,7fr)] md:p-6">
			<form className="flex flex-col gap-4" onSubmit={(e) => e.preventDefault()} aria-label="Repository instruction details">
				<div>
					<label htmlFor={`${id}-name`} className={labelClass}>
						Project name
					</label>
					<input
						id={`${id}-name`}
						className={`${inputClass} mt-1.5`}
						value={form.projectName}
						onChange={(e) => update("projectName", e.target.value)}
						placeholder="Acme Web"
					/>
				</div>

				<div>
					<label htmlFor={`${id}-overview`} className={labelClass}>
						Project overview
					</label>
					<textarea
						id={`${id}-overview`}
						rows={2}
						className={`${textareaClass} mt-1.5`}
						value={form.overview}
						onChange={(e) => update("overview", e.target.value)}
						placeholder="Stack, framework, database, and what the repo ships."
					/>
				</div>

				<fieldset className="grid gap-3 sm:grid-cols-2">
					<legend className={labelClass}>Commands (leave blank to omit)</legend>
					<div>
						<label htmlFor={`${id}-install`} className="text-muted block text-xs">
							Install
						</label>
						<input
							id={`${id}-install`}
							className={`${inputClass} mt-1 font-mono text-[13px]`}
							value={form.installCmd}
							onChange={(e) => update("installCmd", e.target.value)}
							spellCheck={false}
						/>
					</div>
					<div>
						<label htmlFor={`${id}-dev`} className="text-muted block text-xs">
							Dev server
						</label>
						<input
							id={`${id}-dev`}
							className={`${inputClass} mt-1 font-mono text-[13px]`}
							value={form.devCmd}
							onChange={(e) => update("devCmd", e.target.value)}
							spellCheck={false}
						/>
					</div>
					<div>
						<label htmlFor={`${id}-build`} className="text-muted block text-xs">
							Build
						</label>
						<input
							id={`${id}-build`}
							className={`${inputClass} mt-1 font-mono text-[13px]`}
							value={form.buildCmd}
							onChange={(e) => update("buildCmd", e.target.value)}
							spellCheck={false}
						/>
					</div>
					<div>
						<label htmlFor={`${id}-test`} className="text-muted block text-xs">
							Test
						</label>
						<input
							id={`${id}-test`}
							className={`${inputClass} mt-1 font-mono text-[13px]`}
							value={form.testCmd}
							onChange={(e) => update("testCmd", e.target.value)}
							spellCheck={false}
						/>
					</div>
					<div className="sm:col-span-2">
						<label htmlFor={`${id}-lint`} className="text-muted block text-xs">
							Lint / typecheck
						</label>
						<input
							id={`${id}-lint`}
							className={`${inputClass} mt-1 font-mono text-[13px]`}
							value={form.lintCmd}
							onChange={(e) => update("lintCmd", e.target.value)}
							spellCheck={false}
						/>
					</div>
				</fieldset>

				<div>
					<label htmlFor={`${id}-layout`} className={labelClass}>
						Key folders (one per line)
					</label>
					<textarea
						id={`${id}-layout`}
						rows={3}
						className={`${textareaClass} mt-1.5`}
						value={form.layout}
						onChange={(e) => update("layout", e.target.value)}
					/>
				</div>

				<div>
					<label htmlFor={`${id}-conventions`} className={labelClass}>
						Code style and conventions (one per line)
					</label>
					<textarea
						id={`${id}-conventions`}
						rows={3}
						className={`${textareaClass} mt-1.5`}
						value={form.conventions}
						onChange={(e) => update("conventions", e.target.value)}
					/>
				</div>

				<div>
					<label htmlFor={`${id}-do`} className={labelClass}>
						Always do (one per line)
					</label>
					<textarea
						id={`${id}-do`}
						rows={2}
						className={`${textareaClass} mt-1.5`}
						value={form.alwaysDo}
						onChange={(e) => update("alwaysDo", e.target.value)}
					/>
				</div>

				<div>
					<label htmlFor={`${id}-dont`} className={labelClass}>
						Never do (one per line)
					</label>
					<textarea
						id={`${id}-dont`}
						rows={2}
						className={`${textareaClass} mt-1.5`}
						value={form.neverDo}
						onChange={(e) => update("neverDo", e.target.value)}
					/>
				</div>

				<fieldset>
					<legend className={labelClass}>CLAUDE.md setup</legend>
					<div className="border-line bg-bg mt-2 inline-flex flex-wrap rounded-lg border p-0.5">
						{(
							[
								{ value: "import", label: "CLAUDE.md with @AGENTS.md" },
								{ value: "agents-only", label: "AGENTS.md only" },
							] as { value: ClaudeMdMode; label: string }[]
						).map((opt) => (
							<button
								key={opt.value}
								type="button"
								aria-pressed={form.claudeMode === opt.value}
								onClick={() => update("claudeMode", opt.value)}
								className="text-muted hover:text-ink aria-pressed:bg-bg-subtle aria-pressed:text-ink rounded-md px-3 py-1.5 text-xs font-medium transition-colors"
							>
								{opt.label}
							</button>
						))}
					</div>
				</fieldset>

				{form.claudeMode === "import" && (
					<div>
						<label htmlFor={`${id}-claude`} className={labelClass}>
							Optional Claude Code–only notes
						</label>
						<textarea
							id={`${id}-claude`}
							rows={2}
							className={`${textareaClass} mt-1.5`}
							value={form.claudeNotes}
							onChange={(e) => update("claudeNotes", e.target.value)}
							placeholder="Use plan mode for billing changes"
						/>
					</div>
				)}
			</form>

			<div className="flex min-w-0 flex-col gap-4">
				<FileOutput
					filename="AGENTS.md"
					subtitle={`${output.agentsLineCount} lines · Commit at the repository root.`}
					content={output.agentsMd}
				/>
				{output.claudeMd && (
					<FileOutput
						filename="CLAUDE.md"
						subtitle="Imports AGENTS.md via @AGENTS.md so shared rules stay in one place."
						content={output.claudeMd}
					/>
				)}
				<p className="text-muted text-[13px]">
					Keep instruction files concise and specific to what an agent cannot infer from your code. Nothing typed here leaves your browser.
				</p>
			</div>
		</div>
	);
}

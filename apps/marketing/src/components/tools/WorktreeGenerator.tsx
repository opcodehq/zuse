import { Check, Copy, Plus, X } from "lucide-react";
import { useId, useMemo, useState } from "react";
import {
	DEFAULT_OPTIONS,
	generateWorktreeCommands,
	MAX_WORKTREES,
	numberedBranches,
	type BranchMode,
	type InstallCommand,
} from "@/lib/git-worktree-commands";

type Naming = "numbered" | "custom";

const inputClass =
	"border-line bg-bg text-ink placeholder:text-faint focus:border-ink w-full rounded-lg border px-3 py-2 text-[15px] outline-none transition-colors";
const labelClass = "text-ink block text-sm font-medium";
const hintClass = "text-muted mt-1 text-[13px] leading-snug";

function Segmented<T extends string>({
	label,
	value,
	options,
	onChange,
}: {
	label: string;
	value: T;
	options: { value: T; label: string }[];
	onChange: (value: T) => void;
}) {
	return (
		<fieldset>
			<legend className={labelClass}>{label}</legend>
			<div className="border-line bg-bg-subtle mt-2 inline-flex rounded-lg border p-0.5">
				{options.map((option) => (
					<button
						key={option.value}
						type="button"
						aria-pressed={value === option.value}
						onClick={() => onChange(option.value)}
						className="text-muted hover:text-ink aria-pressed:bg-bg aria-pressed:text-ink aria-pressed:shadow-sm rounded-md px-3 py-1.5 text-sm transition-colors"
					>
						{option.label}
					</button>
				))}
			</div>
		</fieldset>
	);
}

function CommandBlock({ title, note, code }: { title: string; note: string; code: string }) {
	const [copied, setCopied] = useState(false);
	async function copy() {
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
				<code>{code || "Fix the errors above to see the commands."}</code>
			</pre>
		</div>
	);
}

export function WorktreeGenerator() {
	const id = useId();
	const [base, setBase] = useState(DEFAULT_OPTIONS.base);
	const [mode, setMode] = useState<BranchMode>("new");
	const [naming, setNaming] = useState<Naming>("numbered");
	const [prefix, setPrefix] = useState("agent-");
	const [count, setCount] = useState(3);
	const [custom, setCustom] = useState<string[]>(["fix-login", "csv-export"]);
	const [folder, setFolder] = useState(DEFAULT_OPTIONS.folder);
	const [copyEnv, setCopyEnv] = useState(false);
	const [copyFile, setCopyFile] = useState(".env");
	const [install, setInstall] = useState<InstallCommand>("none");

	const branches = mode === "existing" || naming === "custom" ? custom : numberedBranches(prefix, count);

	const result = useMemo(
		() =>
			generateWorktreeCommands({
				base,
				mode,
				branches,
				folder,
				copyFile: copyEnv ? copyFile : "",
				install,
			}),
		[base, mode, branches, folder, copyEnv, copyFile, install],
	);

	const setCustomAt = (index: number, value: string) =>
		setCustom((list) => list.map((item, i) => (i === index ? value : item)));

	return (
		<div className="border-line bg-bg-subtle grid gap-6 rounded-2xl border p-4 md:grid-cols-[minmax(0,5fr)_minmax(0,7fr)] md:p-6">
			<form className="flex flex-col gap-5" onSubmit={(event) => event.preventDefault()} aria-label="Worktree options">
				{mode === "new" && (
					<div>
						<label htmlFor={`${id}-base`} className={labelClass}>
							Start from
						</label>
						<input
							id={`${id}-base`}
							className={`${inputClass} mt-2 font-mono`}
							value={base}
							onChange={(event) => setBase(event.target.value)}
							spellCheck={false}
							autoComplete="off"
						/>
						<p className={hintClass}>A branch, tag or commit, such as main or origin/main.</p>
					</div>
				)}

				<Segmented
					label="Branches"
					value={mode}
					onChange={setMode}
					options={[
						{ value: "new", label: "Create new branches" },
						{ value: "existing", label: "Use existing branches" },
					]}
				/>

				{mode === "new" && (
					<Segmented
						label="Name them"
						value={naming}
						onChange={setNaming}
						options={[
							{ value: "numbered", label: "By count" },
							{ value: "custom", label: "Custom names" },
						]}
					/>
				)}

				{mode === "new" && naming === "numbered" ? (
					<div className="grid grid-cols-[1fr_7rem] gap-3">
						<div>
							<label htmlFor={`${id}-prefix`} className={labelClass}>
								Branch prefix
							</label>
							<input
								id={`${id}-prefix`}
								className={`${inputClass} mt-2 font-mono`}
								value={prefix}
								onChange={(event) => setPrefix(event.target.value)}
								spellCheck={false}
								autoComplete="off"
							/>
						</div>
						<div>
							<label htmlFor={`${id}-count`} className={labelClass}>
								Worktrees
							</label>
							<input
								id={`${id}-count`}
								type="number"
								min={1}
								max={MAX_WORKTREES}
								className={`${inputClass} mt-2`}
								value={count}
								onChange={(event) => setCount(Number(event.target.value))}
							/>
						</div>
					</div>
				) : (
					<div>
						<span className={labelClass}>{mode === "existing" ? "Existing branches" : "Branch names"}</span>
						<div className="mt-2 flex flex-col gap-2">
							{custom.map((name, index) => (
								<div key={index} className="flex gap-2">
									<input
										aria-label={`Branch ${index + 1}`}
										className={`${inputClass} font-mono`}
										value={name}
										onChange={(event) => setCustomAt(index, event.target.value)}
										spellCheck={false}
										autoComplete="off"
									/>
									<button
										type="button"
										aria-label={`Remove branch ${index + 1}`}
										onClick={() => setCustom((list) => list.filter((_, i) => i !== index))}
										disabled={custom.length <= 1}
										className="border-line text-muted hover:text-ink rounded-lg border px-2.5 disabled:opacity-40"
									>
										<X size={15} aria-hidden="true" />
									</button>
								</div>
							))}
						</div>
						{custom.length < MAX_WORKTREES && (
							<button
								type="button"
								onClick={() => setCustom((list) => [...list, ""])}
								className="text-ink mt-2 inline-flex items-center gap-1 text-sm underline-offset-4 hover:underline"
							>
								<Plus size={15} aria-hidden="true" /> Add branch
							</button>
						)}
					</div>
				)}

				<div>
					<label htmlFor={`${id}-folder`} className={labelClass}>
						Worktree folder
					</label>
					<input
						id={`${id}-folder`}
						className={`${inputClass} mt-2 font-mono`}
						value={folder}
						onChange={(event) => setFolder(event.target.value)}
						spellCheck={false}
						autoComplete="off"
					/>
					<p className={hintClass}>
						Relative to the repository root. <code>..</code> puts each worktree next to the repo; <code>.worktrees</code> keeps them inside it.
					</p>
				</div>

				<fieldset className="flex flex-col gap-3">
					<legend className={labelClass}>Prepare each new worktree</legend>
					<label className="text-ink flex items-center gap-2 text-sm">
						<input type="checkbox" checked={copyEnv} onChange={(event) => setCopyEnv(event.target.checked)} className="accent-ink size-4" />
						Copy an ignored file, such as a local env file
					</label>
					{copyEnv && (
						<input
							aria-label="File to copy"
							className={`${inputClass} font-mono`}
							value={copyFile}
							onChange={(event) => setCopyFile(event.target.value)}
							spellCheck={false}
							autoComplete="off"
						/>
					)}
					<div>
						<label htmlFor={`${id}-install`} className={labelClass}>
							Install dependencies
						</label>
						<select
							id={`${id}-install`}
							className={`${inputClass} mt-2`}
							value={install}
							onChange={(event) => setInstall(event.target.value as InstallCommand)}
						>
							<option value="none">Don't install</option>
							<option value="bun">bun install</option>
							<option value="npm">npm install</option>
							<option value="pnpm">pnpm install</option>
							<option value="yarn">yarn install</option>
						</select>
					</div>
				</fieldset>
			</form>

			<div className="flex min-w-0 flex-col gap-4">
				{result.errors.length > 0 && (
					<ul role="alert" className="rounded-xl border border-red-500/40 bg-red-500/5 px-4 py-3 text-sm text-red-700 dark:text-red-300">
						{result.errors.map((error) => (
							<li key={error}>{error}</li>
						))}
					</ul>
				)}
				{result.warnings.length > 0 && (
					<ul className="border-line text-muted rounded-xl border px-4 py-3 text-sm">
						{result.warnings.map((warning) => (
							<li key={warning}>{warning}</li>
						))}
					</ul>
				)}
				{result.plans.length > 0 && (
					<div className="flex flex-wrap gap-2" aria-label="Worktrees to create">
						{result.plans.map((plan) => (
							<span key={plan.branch} className="border-line bg-bg text-ink-2 rounded-full border px-3 py-1 font-mono text-xs">
								{plan.branch} → {plan.path}
							</span>
						))}
					</div>
				)}
				<CommandBlock title="Create worktrees" note="Paste into a terminal at the repository root." code={result.create} />
				<CommandBlock
					title="Clean up afterwards"
					note={
						mode === "new"
							? "Removes each worktree, then deletes its branch only if it is merged."
							: "Removes each worktree and keeps the branches."
					}
					code={result.cleanup}
				/>
				<p className="text-muted text-[13px]">Commands are written for bash, zsh and other POSIX shells, including Git Bash and WSL on Windows. Nothing you type here leaves your browser.</p>
			</div>
		</div>
	);
}

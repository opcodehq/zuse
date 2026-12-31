import { Check, Copy } from "lucide-react";
import { useId, useMemo, useState } from "react";
import {
	convertMcpConfig,
	SAMPLE_CLAUDE_CLI,
	SAMPLE_CODEX_TOML,
	SAMPLE_HTTP_JSON,
	SAMPLE_STDIO_JSON,
	type McpInputFormat,
} from "@/lib/mcp-config-converter";

const textareaClass =
	"border-line bg-bg text-ink placeholder:text-faint focus:border-ink w-full rounded-lg border px-3 py-2 font-mono text-[13px] leading-relaxed outline-none transition-colors";
const labelClass = "text-ink block text-sm font-medium";

function OutputCard({ title, pathNote, code }: { title: string; pathNote: string; code: string }) {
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
					<p className="text-muted text-[13px]">{pathNote}</p>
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
				<code>{code || "Paste a valid MCP server config on the left."}</code>
			</pre>
		</div>
	);
}

const FORMATS: { value: McpInputFormat; label: string }[] = [
	{ value: "auto", label: "Auto-detect" },
	{ value: "json", label: "JSON (.mcp.json)" },
	{ value: "codex-toml", label: "Codex config.toml" },
	{ value: "claude-cli", label: "claude mcp add" },
];

export function McpConfigConverter() {
	const id = useId();
	const [input, setInput] = useState(SAMPLE_STDIO_JSON);
	const [format, setFormat] = useState<McpInputFormat>("auto");

	const result = useMemo(() => convertMcpConfig(input, format), [input, format]);

	return (
		<div className="border-line bg-bg-subtle grid gap-6 rounded-2xl border p-4 md:grid-cols-[minmax(0,5fr)_minmax(0,7fr)] md:p-6">
			<form className="flex flex-col gap-4" onSubmit={(e) => e.preventDefault()} aria-label="MCP configuration input">
				<fieldset>
					<legend className={labelClass}>Input format</legend>
					<div className="border-line bg-bg mt-2 inline-flex flex-wrap rounded-lg border p-0.5">
						{FORMATS.map((f) => (
							<button
								key={f.value}
								type="button"
								aria-pressed={format === f.value}
								onClick={() => setFormat(f.value)}
								className="text-muted hover:text-ink aria-pressed:bg-bg-subtle aria-pressed:text-ink rounded-md px-2.5 py-1.5 text-xs font-medium transition-colors"
							>
								{f.label}
							</button>
						))}
					</div>
				</fieldset>

				<div className="flex flex-wrap gap-2">
					<button
						type="button"
						onClick={() => {
							setFormat("auto");
							setInput(SAMPLE_STDIO_JSON);
						}}
						className="border-line text-ink hover:border-ink rounded-md border px-2.5 py-1 text-xs transition-colors"
					>
						Stdio JSON
					</button>
					<button
						type="button"
						onClick={() => {
							setFormat("auto");
							setInput(SAMPLE_HTTP_JSON);
						}}
						className="border-line text-ink hover:border-ink rounded-md border px-2.5 py-1 text-xs transition-colors"
					>
						Remote HTTP JSON
					</button>
					<button
						type="button"
						onClick={() => {
							setFormat("auto");
							setInput(SAMPLE_CODEX_TOML);
						}}
						className="border-line text-ink hover:border-ink rounded-md border px-2.5 py-1 text-xs transition-colors"
					>
						Codex TOML
					</button>
					<button
						type="button"
						onClick={() => {
							setFormat("auto");
							setInput(SAMPLE_CLAUDE_CLI);
						}}
						className="border-line text-ink hover:border-ink rounded-md border px-2.5 py-1 text-xs transition-colors"
					>
						Claude CLI
					</button>
				</div>

				<div>
					<label htmlFor={`${id}-input`} className={labelClass}>
						Source MCP configuration
					</label>
					<textarea
						id={`${id}-input`}
						rows={14}
						className={`${textareaClass} mt-2`}
						value={input}
						onChange={(e) => setInput(e.target.value)}
						placeholder="Paste .mcp.json, .cursor/mcp.json, Codex config.toml, or a claude mcp add command"
						spellCheck={false}
					/>
					<p className="text-muted mt-1.5 text-[13px]">
						{result.detectedFormat
							? `Parsed ${result.servers.length} server${result.servers.length === 1 ? "" : "s"} as ${result.detectedFormat}.`
							: "Supports stdio and remote HTTP servers."}
					</p>
				</div>

				{result.errors.length > 0 && (
					<ul role="alert" className="rounded-xl border border-red-500/40 bg-red-500/5 px-4 py-3 text-sm text-red-700 dark:text-red-300">
						{result.errors.map((err) => (
							<li key={err}>{err}</li>
						))}
					</ul>
				)}

				{result.notes.length > 0 && (
					<ul className="border-line text-muted space-y-1 rounded-xl border px-4 py-3 text-sm">
						{result.notes.map((n) => (
							<li key={n}>{n}</li>
						))}
					</ul>
				)}
			</form>

			<div className="flex min-w-0 flex-col gap-4">
				<OutputCard
					title="Claude Code (.mcp.json)"
					pathNote="Project root .mcp.json (includes explicit type field required for HTTP servers)."
					code={result.claudeJson}
				/>
				<OutputCard
					title="Claude Code CLI"
					pathNote="Add --scope project to write directly to .mcp.json."
					code={result.claudeCli}
				/>
				<OutputCard
					title="OpenAI Codex (config.toml)"
					pathNote="~/.codex/config.toml or project-scoped .codex/config.toml."
					code={result.codexToml}
				/>
				<OutputCard
					title="OpenAI Codex CLI"
					pathNote="Registers the server in ~/.codex/config.toml."
					code={result.codexCli}
				/>
				<OutputCard
					title="Cursor / Grok Build (.cursor/mcp.json)"
					pathNote="Project .cursor/mcp.json or global ~/.cursor/mcp.json."
					code={result.cursorJson}
				/>
				<p className="text-muted text-[13px]">
					Avoid pasting real API keys or tokens into shared files; use environment variables instead. All conversion happens locally in your browser.
				</p>
			</div>
		</div>
	);
}

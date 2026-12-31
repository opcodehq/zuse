import { shellQuote } from "./git-worktree-commands";

/**
 * Bidirectional MCP server configuration converter between:
 * - Claude Code (.mcp.json and `claude mcp add`)
 * - OpenAI Codex (~/.codex/config.toml `[mcp_servers.<name>]` and `codex mcp add`)
 * - Cursor / Grok Build (.cursor/mcp.json)
 *
 * Everything runs in the browser; nothing is sent anywhere.
 */

export type McpTransport = "stdio" | "http";

export interface McpServerDef {
	name: string;
	transport: McpTransport;
	// stdio
	command?: string;
	args?: string[];
	env?: Record<string, string>;
	cwd?: string;
	// remote HTTP
	url?: string;
	headers?: Record<string, string>;
	/** Optional Codex-specific fields preserved as notes when converting away. */
	codexEnvVars?: string[];
	codexBearerTokenEnvVar?: string;
	codexEnvHttpHeaders?: Record<string, string>;
}

export type McpInputFormat = "auto" | "json" | "codex-toml" | "claude-cli";

export interface ParseResult {
	detectedFormat: Exclude<McpInputFormat, "auto">;
	servers: McpServerDef[];
	errors: string[];
	notes: string[];
}

export interface ConversionResult {
	detectedFormat: Exclude<McpInputFormat, "auto"> | null;
	servers: McpServerDef[];
	errors: string[];
	notes: string[];
	claudeJson: string;
	claudeCli: string;
	codexToml: string;
	codexCli: string;
	cursorJson: string;
}

export const SAMPLE_STDIO_JSON = `{
  "mcpServers": {
    "context7": {
      "type": "stdio",
      "command": "npx",
      "args": ["-y", "@upstash/context7-mcp"],
      "env": {
        "CONTEXT7_API_KEY": "your-api-key"
      }
    }
  }
}`;

export const SAMPLE_HTTP_JSON = `{
  "mcpServers": {
    "notion": {
      "type": "http",
      "url": "https://mcp.notion.com/mcp",
      "headers": {
        "Authorization": "Bearer your-token"
      }
    }
  }
}`;

export const SAMPLE_CODEX_TOML = `[mcp_servers.context7]
command = "npx"
args = ["-y", "@upstash/context7-mcp"]

[mcp_servers.context7.env]
CONTEXT7_API_KEY = "your-api-key"`;

export const SAMPLE_CLAUDE_CLI = `claude mcp add --env AIRTABLE_API_KEY=your-key --transport stdio airtable -- npx -y airtable-mcp-server`;

/** Tokenize a single POSIX-like shell command line (handles single/double quotes and backslash escapes). */
export function tokenizeShell(line: string): string[] {
	const tokens: string[] = [];
	let current = "";
	let inSingle = false;
	let inDouble = false;
	let hasToken = false;

	// Join line continuations (`\` followed by newline)
	const normalized = line.replace(/\\\r?\n/g, " ");

	for (let i = 0; i < normalized.length; i++) {
		const ch = normalized[i];
		if (inSingle) {
			if (ch === "'") inSingle = false;
			else current += ch;
			continue;
		}
		if (inDouble) {
			if (ch === '"') {
				inDouble = false;
			} else if (ch === "\\" && i + 1 < normalized.length && ['"', "\\", "$", "`"].includes(normalized[i + 1])) {
				current += normalized[++i];
			} else {
				current += ch;
			}
			continue;
		}
		if (ch === "'") {
			inSingle = true;
			hasToken = true;
		} else if (ch === '"') {
			inDouble = true;
			hasToken = true;
		} else if (ch === "\\" && i + 1 < normalized.length) {
			current += normalized[++i];
			hasToken = true;
		} else if (/\s/.test(ch)) {
			if (hasToken) {
				tokens.push(current);
				current = "";
				hasToken = false;
			}
		} else {
			current += ch;
			hasToken = true;
		}
	}
	if (hasToken) tokens.push(current);
	return tokens;
}

/** Cursor writes environment variables as `${env:NAME}`; Claude Code and Codex-style placeholders use `${NAME}`. */
const CURSOR_ENV_PLACEHOLDER = /\$\{env:([A-Za-z_][A-Za-z0-9_.-]*)\}/g;

/** Cursor-only variables that Claude Code and Codex have no equivalent for. */
const CURSOR_ONLY_VARIABLE =
	/\$\{(workspaceFolder|workspaceFolderBasename|userHome|pathSeparator|\/|file|fileBasename|fileBasenameNoExtension|fileDirname|fileExtname|relativeFile|cwd|lineNumber|selectedText|execPath)\}/g;

function normalizeCursorEnv(value: string): string {
	return value.replace(CURSOR_ENV_PLACEHOLDER, "${$1}");
}

function parseJsonConfig(raw: string): ParseResult {
	const errors: string[] = [];
	const notes: string[] = [];
	const servers: McpServerDef[] = [];

	let parsed: unknown;
	try {
		parsed = JSON.parse(raw);
	} catch (err) {
		return {
			detectedFormat: "json",
			servers: [],
			errors: [`Invalid JSON: ${err instanceof Error ? err.message : "could not parse input"}`],
			notes: [],
		};
	}

	if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
		return { detectedFormat: "json", servers: [], errors: ["JSON root must be an object."], notes: [] };
	}

	const root = parsed as Record<string, unknown>;
	const map =
		root.mcpServers && typeof root.mcpServers === "object" && !Array.isArray(root.mcpServers)
			? (root.mcpServers as Record<string, unknown>)
			: root;

	for (const [name, entry] of Object.entries(map)) {
		if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
			errors.push(`Server "${name}" must be an object.`);
			continue;
		}
		const obj = entry as Record<string, unknown>;
		const rawType = typeof obj.type === "string" ? obj.type.toLowerCase() : "";
		const hasUrl = typeof obj.url === "string" && obj.url.trim().length > 0;
		const hasCommand = typeof obj.command === "string" && obj.command.trim().length > 0;

		if (rawType === "sse" || rawType === "ws") {
			notes.push(`Server "${name}" uses "${rawType}". Converted as remote HTTP; verify transport support in the target client.`);
		}

		if (hasUrl || rawType === "http" || rawType === "streamable-http" || rawType === "sse") {
			if (!hasUrl) {
				errors.push(`Remote server "${name}" is missing a "url" string.`);
				continue;
			}
			const headers: Record<string, string> = {};
			if (obj.headers && typeof obj.headers === "object" && !Array.isArray(obj.headers)) {
				for (const [k, v] of Object.entries(obj.headers as Record<string, unknown>)) {
					if (typeof v === "string") headers[k] = normalizeCursorEnv(v);
				}
			}
			servers.push({
				name,
				transport: "http",
				url: normalizeCursorEnv((obj.url as string).trim()),
				headers: Object.keys(headers).length > 0 ? headers : undefined,
			});
		} else if (hasCommand) {
			const args = Array.isArray(obj.args) ? obj.args.map((a) => normalizeCursorEnv(String(a))) : [];
			const env: Record<string, string> = {};
			if (obj.env && typeof obj.env === "object" && !Array.isArray(obj.env)) {
				for (const [k, v] of Object.entries(obj.env as Record<string, unknown>)) {
					if (typeof v === "string") env[k] = normalizeCursorEnv(v);
				}
			}
			const cwd = typeof obj.cwd === "string" && obj.cwd.trim() ? normalizeCursorEnv(obj.cwd.trim()) : undefined;
			servers.push({
				name,
				transport: "stdio",
				command: normalizeCursorEnv((obj.command as string).trim()),
				args: args.length > 0 ? args : undefined,
				env: Object.keys(env).length > 0 ? env : undefined,
				cwd,
			});
		} else {
			errors.push(`Server "${name}" needs either a "command" (stdio) or a "url" (HTTP).`);
		}
	}

	if (servers.length === 0 && errors.length === 0) {
		errors.push('No MCP servers found. Expected `{ "mcpServers": { ... } }`.');
	}

	const cursorOnly = new Set<string>();
	for (const srv of servers) {
		const values = [srv.command, srv.url, srv.cwd, ...(srv.args ?? []), ...Object.values(srv.env ?? {}), ...Object.values(srv.headers ?? {})];
		for (const v of values) {
			if (!v) continue;
			for (const m of v.matchAll(CURSOR_ONLY_VARIABLE)) cursorOnly.add(m[0]);
		}
	}
	if (cursorOnly.size > 0) {
		notes.push(
			`Cursor-only variable${cursorOnly.size === 1 ? "" : "s"} ${[...cursorOnly].join(", ")} ${cursorOnly.size === 1 ? "has" : "have"} no equivalent in Claude Code or Codex. Replace ${cursorOnly.size === 1 ? "it" : "them"} with a fixed value or an environment variable in the Claude Code and Codex outputs.`,
		);
	}

	return { detectedFormat: "json", servers, errors, notes };
}

function unquoteTomlString(raw: string): string {
	const t = raw.trim();
	if ((t.startsWith('"') && t.endsWith('"')) || (t.startsWith("'") && t.endsWith("'"))) {
		if (t.startsWith('"')) {
			try {
				return JSON.parse(t);
			} catch {
				return t.slice(1, -1);
			}
		}
		return t.slice(1, -1);
	}
	return t;
}

function parseTomlStringArray(raw: string): string[] {
	const t = raw.trim();
	if (!t.startsWith("[") || !t.endsWith("]")) return [];
	const inner = t.slice(1, -1).trim();
	if (!inner) return [];
	const items: string[] = [];
	let cur = "";
	let quote: '"' | "'" | null = null;
	for (let i = 0; i < inner.length; i++) {
		const ch = inner[i];
		if (quote) {
			cur += ch;
			if (ch === "\\" && quote === '"' && i + 1 < inner.length) {
				cur += inner[++i];
			} else if (ch === quote) {
				quote = null;
			}
		} else if (ch === '"' || ch === "'") {
			quote = ch;
			cur += ch;
		} else if (ch === ",") {
			if (cur.trim()) items.push(unquoteTomlString(cur));
			cur = "";
		} else {
			cur += ch;
		}
	}
	if (cur.trim()) items.push(unquoteTomlString(cur));
	return items;
}

function parseTomlInlineTable(raw: string): Record<string, string> {
	const t = raw.trim();
	if (!t.startsWith("{") || !t.endsWith("}")) return {};
	const inner = t.slice(1, -1).trim();
	if (!inner) return {};
	const out: Record<string, string> = {};
	for (const part of inner.split(",")) {
		const eq = part.indexOf("=");
		if (eq === -1) continue;
		const key = unquoteTomlString(part.slice(0, eq));
		const val = unquoteTomlString(part.slice(eq + 1));
		if (key) out[key] = val;
	}
	return out;
}

function stripTomlComment(line: string): string {
	let quote: '"' | "'" | null = null;
	for (let i = 0; i < line.length; i++) {
		const ch = line[i];
		if (quote) {
			if (ch === "\\" && quote === '"') i++;
			else if (ch === quote) quote = null;
		} else if (ch === '"' || ch === "'") {
			quote = ch;
		} else if (ch === "#") {
			return line.slice(0, i);
		}
	}
	return line;
}

function parseCodexToml(raw: string): ParseResult {
	const errors: string[] = [];
	const notes: string[] = [];
	const map = new Map<string, Partial<McpServerDef>>();

	let currentServer: string | null = null;
	let currentSubtable: "env" | "http_headers" | "env_http_headers" | null = null;

	const ensure = (name: string) => {
		let entry = map.get(name);
		if (!entry) {
			entry = { name };
			map.set(name, entry);
		}
		return entry;
	};

	for (const rawLine of raw.split(/\r?\n/)) {
		const line = stripTomlComment(rawLine).trim();
		if (!line) continue;

		const headerMatch = line.match(/^\[mcp_servers\.("[^"]+"|'[^']+'|[A-Za-z0-9_-]+)(?:\.(env|http_headers|env_http_headers))?\]$/);
		if (headerMatch) {
			currentServer = unquoteTomlString(headerMatch[1]);
			currentSubtable = (headerMatch[2] as "env" | "http_headers" | "env_http_headers" | undefined) ?? null;
			ensure(currentServer);
			continue;
		}

		if (line.startsWith("[")) {
			currentServer = null;
			currentSubtable = null;
			continue;
		}

		if (!currentServer) continue;
		const eq = line.indexOf("=");
		if (eq === -1) continue;

		const key = unquoteTomlString(line.slice(0, eq));
		const valRaw = line.slice(eq + 1).trim();
		const entry = ensure(currentServer);

		if (currentSubtable === "env") {
			entry.env = { ...(entry.env ?? {}), [key]: unquoteTomlString(valRaw) };
			continue;
		}
		if (currentSubtable === "http_headers") {
			entry.headers = { ...(entry.headers ?? {}), [key]: unquoteTomlString(valRaw) };
			continue;
		}
		if (currentSubtable === "env_http_headers") {
			entry.codexEnvHttpHeaders = { ...(entry.codexEnvHttpHeaders ?? {}), [key]: unquoteTomlString(valRaw) };
			continue;
		}

		if (key === "command") {
			entry.command = unquoteTomlString(valRaw);
		} else if (key === "args") {
			entry.args = parseTomlStringArray(valRaw);
		} else if (key === "cwd") {
			entry.cwd = unquoteTomlString(valRaw);
		} else if (key === "url") {
			entry.url = unquoteTomlString(valRaw);
		} else if (key === "env" && valRaw.startsWith("{")) {
			entry.env = { ...(entry.env ?? {}), ...parseTomlInlineTable(valRaw) };
		} else if (key === "http_headers" && valRaw.startsWith("{")) {
			entry.headers = { ...(entry.headers ?? {}), ...parseTomlInlineTable(valRaw) };
		} else if (key === "env_http_headers" && valRaw.startsWith("{")) {
			entry.codexEnvHttpHeaders = { ...(entry.codexEnvHttpHeaders ?? {}), ...parseTomlInlineTable(valRaw) };
		} else if (key === "env_vars") {
			entry.codexEnvVars = parseTomlStringArray(valRaw);
		} else if (key === "bearer_token_env_var") {
			entry.codexBearerTokenEnvVar = unquoteTomlString(valRaw);
		}
	}

	const servers: McpServerDef[] = [];
	for (const entry of map.values()) {
		if (entry.url) {
			const headers: Record<string, string> = { ...(entry.headers ?? {}) };
			if (entry.codexBearerTokenEnvVar && !headers.Authorization) {
				headers.Authorization = `Bearer \${${entry.codexBearerTokenEnvVar}}`;
				notes.push(
					`Server "${entry.name}" uses Codex bearer_token_env_var = "${entry.codexBearerTokenEnvVar}". Mapped to an Authorization header placeholder for JSON configs.`,
				);
			}
			if (entry.codexEnvHttpHeaders) {
				for (const [h, envVar] of Object.entries(entry.codexEnvHttpHeaders)) {
					if (!headers[h]) headers[h] = `\${${envVar}}`;
				}
				notes.push(
					`Server "${entry.name}" uses Codex env_http_headers. Mapped to \${VAR} placeholders in JSON configs (Cursor uses \${env:VAR}).`,
				);
			}
			servers.push({
				name: entry.name!,
				transport: "http",
				url: entry.url,
				headers: Object.keys(headers).length > 0 ? headers : undefined,
				codexBearerTokenEnvVar: entry.codexBearerTokenEnvVar,
				codexEnvHttpHeaders: entry.codexEnvHttpHeaders,
			});
		} else if (entry.command) {
			if (entry.codexEnvVars && entry.codexEnvVars.length > 0) {
				notes.push(
					`Server "${entry.name}" forwards host variables via Codex env_vars (${entry.codexEnvVars.join(", ")}). JSON configs do not have an env_vars allowlist; add them to env if needed.`,
				);
			}
			servers.push({
				name: entry.name!,
				transport: "stdio",
				command: entry.command,
				args: entry.args && entry.args.length > 0 ? entry.args : undefined,
				env: entry.env && Object.keys(entry.env).length > 0 ? entry.env : undefined,
				cwd: entry.cwd,
				codexEnvVars: entry.codexEnvVars,
			});
		} else {
			errors.push(`TOML table [mcp_servers.${entry.name}] needs either command or url.`);
		}
	}

	if (servers.length === 0 && errors.length === 0) {
		errors.push("No [mcp_servers.<name>] tables found in the TOML input.");
	}

	return { detectedFormat: "codex-toml", servers, errors, notes };
}

function parseClaudeCli(raw: string): ParseResult {
	const errors: string[] = [];
	const notes: string[] = [];
	const servers: McpServerDef[] = [];

	// Join backslash-newline continuations, then split into separate commands
	const joined = raw.replace(/\\\r?\n/g, " ");
	const lines = joined
		.split(/\r?\n/)
		.map((l) => l.trim())
		.filter((l) => l && !l.startsWith("#"));

	for (const line of lines) {
		const tokens = tokenizeShell(line);
		const addIdx = tokens.findIndex((t, i) => t === "add" && i >= 2 && tokens[i - 1] === "mcp" && tokens[i - 2] === "claude");
		if (addIdx === -1) {
			errors.push(`Could not find "claude mcp add" in line: ${line}`);
			continue;
		}

		const rest = tokens.slice(addIdx + 1);
		const dashDash = rest.indexOf("--");
		const before = dashDash === -1 ? rest : rest.slice(0, dashDash);
		const after = dashDash === -1 ? [] : rest.slice(dashDash + 1);

		let transport: McpTransport = "stdio";
		const env: Record<string, string> = {};
		const headers: Record<string, string> = {};
		const positional: string[] = [];

		for (let i = 0; i < before.length; i++) {
			const tok = before[i];
			if ((tok === "--transport" || tok === "-t") && i + 1 < before.length) {
				const tVal = before[++i].toLowerCase();
				if (tVal === "http" || tVal === "streamable-http" || tVal === "sse") {
					transport = "http";
					if (tVal === "sse") notes.push("SSE transport is deprecated in Claude Code; converted as HTTP.");
				} else {
					transport = "stdio";
				}
			} else if ((tok === "--scope" || tok === "-s") && i + 1 < before.length) {
				i++; // skip scope value
			} else if ((tok === "--env" || tok === "-e") && i + 1 < before.length) {
				// `--env` can be followed by one or more KEY=VALUE pairs
				while (i + 1 < before.length && !before[i + 1].startsWith("-") && before[i + 1].includes("=")) {
					const pair = before[++i];
					const eq = pair.indexOf("=");
					env[pair.slice(0, eq)] = pair.slice(eq + 1);
				}
			} else if ((tok === "--header" || tok === "-H") && i + 1 < before.length) {
				const hdr = before[++i];
				const colon = hdr.indexOf(":");
				if (colon !== -1) {
					headers[hdr.slice(0, colon).trim()] = hdr.slice(colon + 1).trim();
				}
			} else if (!tok.startsWith("-")) {
				positional.push(tok);
			}
		}

		const name = positional[0];
		if (!name) {
			errors.push("Missing server name in `claude mcp add` command.");
			continue;
		}

		if (transport === "http") {
			const url = positional[1];
			if (!url) {
				errors.push(`Missing URL for HTTP server "${name}".`);
				continue;
			}
			servers.push({
				name,
				transport: "http",
				url,
				headers: Object.keys(headers).length > 0 ? headers : undefined,
			});
		} else {
			const cmdParts = after.length > 0 ? after : positional.slice(1);
			if (cmdParts.length === 0) {
				errors.push(`Missing command for stdio server "${name}". Put \`-- <command> [args...]\` after the server name.`);
				continue;
			}
			servers.push({
				name,
				transport: "stdio",
				command: cmdParts[0],
				args: cmdParts.length > 1 ? cmdParts.slice(1) : undefined,
				env: Object.keys(env).length > 0 ? env : undefined,
			});
		}
	}

	return { detectedFormat: "claude-cli", servers, errors, notes };
}

export function detectFormat(raw: string): Exclude<McpInputFormat, "auto"> {
	const trimmed = raw.trim();
	if (trimmed.startsWith("{")) return "json";
	if (/^\[mcp_servers\./m.test(trimmed)) return "codex-toml";
	if (/\bclaude\s+mcp\s+add\b/.test(trimmed)) return "claude-cli";
	return "json";
}

const SAFE_ARG = /^[A-Za-z0-9_@%+=:,./-]+$/;
function shellArg(value: string): string {
	if (value !== "" && SAFE_ARG.test(value)) return value;
	return `'${value.replace(/'/g, "'\\''")}'`;
}

function tomlKey(key: string): string {
	return /^[A-Za-z0-9_-]+$/.test(key) ? key : JSON.stringify(key);
}

function toClaudeJson(servers: McpServerDef[]): string {
	const mcpServers: Record<string, Record<string, unknown>> = {};
	for (const s of servers) {
		if (s.transport === "http") {
			const obj: Record<string, unknown> = { type: "http", url: s.url };
			if (s.headers && Object.keys(s.headers).length > 0) obj.headers = s.headers;
			mcpServers[s.name] = obj;
		} else {
			const obj: Record<string, unknown> = { type: "stdio", command: s.command };
			if (s.args && s.args.length > 0) obj.args = s.args;
			if (s.env && Object.keys(s.env).length > 0) obj.env = s.env;
			mcpServers[s.name] = obj;
		}
	}
	return JSON.stringify({ mcpServers }, null, 2);
}

function toCursorJson(servers: McpServerDef[]): string {
	const mcpServers: Record<string, Record<string, unknown>> = {};
	const cursorOnlyNames = new Set([
		"workspaceFolder",
		"workspaceFolderBasename",
		"userHome",
		"pathSeparator",
		"file",
		"fileBasename",
		"fileBasenameNoExtension",
		"fileDirname",
		"fileExtname",
		"relativeFile",
		"cwd",
		"lineNumber",
		"selectedText",
		"execPath",
	]);
	// Cursor reads ${env:NAME} in command, args, env, url and headers. Leave Cursor path
	// variables such as ${workspaceFolder} and ${userHome} as they are.
	const rewriteCursorEnv = (val: string) =>
		val.replace(/\$\{([A-Za-z_][A-Za-z0-9_.-]*)\}/g, (whole, name: string) =>
			cursorOnlyNames.has(name) ? whole : "${env:" + name + "}",
		);
	const rewriteCursorEnvOpt = (val: string | undefined) => (val === undefined ? undefined : rewriteCursorEnv(val));
	for (const s of servers) {
		if (s.transport === "http") {
			const obj: Record<string, unknown> = { url: rewriteCursorEnvOpt(s.url) };
			if (s.headers && Object.keys(s.headers).length > 0) {
				const mapped: Record<string, string> = {};
				for (const [k, v] of Object.entries(s.headers)) mapped[k] = rewriteCursorEnv(v);
				obj.headers = mapped;
			}
			mcpServers[s.name] = obj;
		} else {
			const obj: Record<string, unknown> = { command: rewriteCursorEnvOpt(s.command) };
			if (s.args && s.args.length > 0) obj.args = s.args.map((a) => rewriteCursorEnv(a));
			if (s.env && Object.keys(s.env).length > 0) {
				const mapped: Record<string, string> = {};
				for (const [k, v] of Object.entries(s.env)) mapped[k] = rewriteCursorEnv(v);
				obj.env = mapped;
			}
			mcpServers[s.name] = obj;
		}
	}
	return JSON.stringify({ mcpServers }, null, 2);
}

function toClaudeCli(servers: McpServerDef[]): string {
	return servers
		.map((s) => {
			if (s.transport === "http") {
				const parts = ["claude mcp add --transport http", shellQuote(s.name), shellQuote(s.url ?? "")];
				if (s.headers) {
					for (const [k, v] of Object.entries(s.headers)) {
						parts.push("--header", shellQuote(`${k}: ${v}`));
					}
				}
				return parts.join(" ");
			}
			// Put --env before --transport stdio so the server name is never parsed as another KEY=VALUE pair.
			const parts = ["claude mcp add"];
			if (s.env) {
				for (const [k, v] of Object.entries(s.env)) {
					parts.push("--env", shellQuote(`${k}=${v}`));
				}
			}
			parts.push("--transport stdio", shellQuote(s.name), "--", shellQuote(s.command ?? ""));
			if (s.args) {
				for (const arg of s.args) parts.push(shellArg(arg));
			}
			return parts.join(" ");
		})
		.join("\n");
}

function toCodexToml(servers: McpServerDef[]): string {
	const blocks: string[] = [];
	for (const s of servers) {
		const k = tomlKey(s.name);
		const lines: string[] = [`[mcp_servers.${k}]`];
		if (s.transport === "http") {
			lines.push(`url = ${JSON.stringify(s.url ?? "")}`);
			// Codex http_headers are static values, so a header that is only an
			// environment placeholder is written to env_http_headers (or
			// bearer_token_env_var for `Authorization: Bearer ${NAME}`).
			let bearer = s.codexBearerTokenEnvVar;
			const staticHeaders: [string, string][] = [];
			const envHeaders: [string, string][] = Object.entries(s.codexEnvHttpHeaders ?? {});
			const envHeaderNames = new Set(envHeaders.map(([h]) => h.toLowerCase()));
			for (const [hk, hv] of Object.entries(s.headers ?? {})) {
				const isAuth = hk.toLowerCase() === "authorization";
				if (isAuth && bearer && hv.trim() === `Bearer \${${bearer}}`) continue;
				const preservedEnv = Object.entries(s.codexEnvHttpHeaders ?? {}).find(([h]) => h.toLowerCase() === hk.toLowerCase());
				if (preservedEnv && hv === `\${${preservedEnv[1]}}`) continue;
				const bearerMatch = isAuth ? hv.trim().match(/^Bearer \$\{([A-Za-z_][A-Za-z0-9_]*)\}$/) : null;
				if (bearerMatch && !bearer) {
					bearer = bearerMatch[1];
					continue;
				}
				const envMatch = hv.trim().match(/^\$\{([A-Za-z_][A-Za-z0-9_]*)\}$/);
				if (envMatch) {
					if (!envHeaderNames.has(hk.toLowerCase())) {
						envHeaders.push([hk, envMatch[1]]);
						envHeaderNames.add(hk.toLowerCase());
					}
					continue;
				}
				staticHeaders.push([hk, hv]);
			}
			if (bearer) {
				lines.push(`bearer_token_env_var = ${JSON.stringify(bearer)}`);
			}
			if (staticHeaders.length > 0) {
				lines.push("");
				lines.push(`[mcp_servers.${k}.http_headers]`);
				for (const [hk, hv] of staticHeaders) {
					lines.push(`${tomlKey(hk)} = ${JSON.stringify(hv)}`);
				}
			}
			if (envHeaders.length > 0) {
				lines.push("");
				lines.push(`[mcp_servers.${k}.env_http_headers]`);
				for (const [hk, ev] of envHeaders) {
					lines.push(`${tomlKey(hk)} = ${JSON.stringify(ev)}`);
				}
			}
		} else {
			lines.push(`command = ${JSON.stringify(s.command ?? "")}`);
			if (s.args && s.args.length > 0) {
				lines.push(`args = [${s.args.map((a) => JSON.stringify(a)).join(", ")}]`);
			}
			if (s.cwd) {
				lines.push(`cwd = ${JSON.stringify(s.cwd)}`);
			}
			if (s.codexEnvVars && s.codexEnvVars.length > 0) {
				lines.push(`env_vars = [${s.codexEnvVars.map((v) => JSON.stringify(v)).join(", ")}]`);
			}
			if (s.env && Object.keys(s.env).length > 0) {
				lines.push("");
				lines.push(`[mcp_servers.${k}.env]`);
				for (const [ek, ev] of Object.entries(s.env)) {
					lines.push(`${tomlKey(ek)} = ${JSON.stringify(ev)}`);
				}
			}
		}
		blocks.push(lines.join("\n"));
	}
	return blocks.join("\n\n");
}

function toCodexCli(servers: McpServerDef[]): string {
	return servers
		.map((s) => {
			if (s.transport === "http") {
				return `codex mcp add ${shellQuote(s.name)} --url ${shellQuote(s.url ?? "")}`;
			}
			const parts = ["codex mcp add", shellQuote(s.name)];
			if (s.env) {
				for (const [k, v] of Object.entries(s.env)) {
					parts.push("--env", shellQuote(`${k}=${v}`));
				}
			}
			parts.push("--", shellQuote(s.command ?? ""));
			if (s.args) {
				for (const arg of s.args) parts.push(shellArg(arg));
			}
			return parts.join(" ");
		})
		.join("\n");
}

export function convertMcpConfig(raw: string, format: McpInputFormat = "auto"): ConversionResult {
	if (!raw.trim()) {
		return {
			detectedFormat: null,
			servers: [],
			errors: [],
			notes: [],
			claudeJson: "",
			claudeCli: "",
			codexToml: "",
			codexCli: "",
			cursorJson: "",
		};
	}

	const chosen = format === "auto" ? detectFormat(raw) : format;
	const parsed =
		chosen === "codex-toml"
			? parseCodexToml(raw)
			: chosen === "claude-cli"
				? parseClaudeCli(raw)
				: parseJsonConfig(raw);

	if (parsed.servers.length === 0) {
		return {
			detectedFormat: parsed.detectedFormat,
			servers: [],
			errors: parsed.errors,
			notes: parsed.notes,
			claudeJson: "",
			claudeCli: "",
			codexToml: "",
			codexCli: "",
			cursorJson: "",
		};
	}

	const notes = [...parsed.notes];
	const withCwd = parsed.servers.filter((s) => s.cwd);
	if (withCwd.length > 0) {
		notes.push(
			`Server${withCwd.length === 1 ? "" : "s"} ${withCwd.map((s) => `"${s.name}"`).join(", ")} set${withCwd.length === 1 ? "s" : ""} cwd, which is kept in the Codex config.toml output but dropped from the Claude Code and Cursor outputs because neither documents a cwd field for MCP servers.`,
		);
	}
	if (parsed.servers.some((s) => s.transport === "http" && s.headers && Object.keys(s.headers).length > 0)) {
		notes.push("For remote HTTP servers with custom headers in Codex, use the config.toml output (`http_headers` or `bearer_token_env_var`).");
	}

	return {
		detectedFormat: parsed.detectedFormat,
		servers: parsed.servers,
		errors: parsed.errors,
		notes,
		claudeJson: toClaudeJson(parsed.servers),
		claudeCli: toClaudeCli(parsed.servers),
		codexToml: toCodexToml(parsed.servers),
		codexCli: toCodexCli(parsed.servers),
		cursorJson: toCursorJson(parsed.servers),
	};
}

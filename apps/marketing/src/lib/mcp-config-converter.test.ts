import { describe, expect, it } from "vitest";
import {
	convertMcpConfig,
	SAMPLE_CLAUDE_CLI,
	SAMPLE_CODEX_TOML,
	SAMPLE_HTTP_JSON,
	SAMPLE_STDIO_JSON,
} from "./mcp-config-converter";

describe("mcp-config-converter", () => {
	it("converts stdio JSON into Claude Code, Codex TOML, Codex CLI, and Cursor JSON", () => {
		const res = convertMcpConfig(SAMPLE_STDIO_JSON);
		expect(res.errors).toEqual([]);
		expect(res.detectedFormat).toBe("json");
		expect(res.servers).toHaveLength(1);

		const claude = JSON.parse(res.claudeJson);
		expect(claude.mcpServers.context7).toEqual({
			type: "stdio",
			command: "npx",
			args: ["-y", "@upstash/context7-mcp"],
			env: { CONTEXT7_API_KEY: "your-api-key" },
		});

		const cursor = JSON.parse(res.cursorJson);
		expect(cursor.mcpServers.context7).toEqual({
			command: "npx",
			args: ["-y", "@upstash/context7-mcp"],
			env: { CONTEXT7_API_KEY: "your-api-key" },
		});

		expect(res.claudeCli).toBe(
			"claude mcp add --env CONTEXT7_API_KEY=your-api-key --transport stdio context7 -- npx -y @upstash/context7-mcp",
		);
		expect(res.codexCli).toBe("codex mcp add context7 --env CONTEXT7_API_KEY=your-api-key -- npx -y @upstash/context7-mcp");
		expect(res.codexToml).toContain("[mcp_servers.context7]");
		expect(res.codexToml).toContain('command = "npx"');
		expect(res.codexToml).toContain('args = ["-y", "@upstash/context7-mcp"]');
		expect(res.codexToml).toContain("[mcp_servers.context7.env]");
		expect(res.codexToml).toContain('CONTEXT7_API_KEY = "your-api-key"');
	});

	it("converts remote HTTP JSON with explicit type: http for Claude Code and http_headers for Codex", () => {
		const res = convertMcpConfig(SAMPLE_HTTP_JSON);
		expect(res.errors).toEqual([]);
		const claude = JSON.parse(res.claudeJson);
		expect(claude.mcpServers.notion).toEqual({
			type: "http",
			url: "https://mcp.notion.com/mcp",
			headers: { Authorization: "Bearer your-token" },
		});
		expect(res.claudeCli).toBe(
			"claude mcp add --transport http notion https://mcp.notion.com/mcp --header 'Authorization: Bearer your-token'",
		);
		expect(res.codexToml).toContain('url = "https://mcp.notion.com/mcp"');
		expect(res.codexToml).toContain("[mcp_servers.notion.http_headers]");
		expect(res.codexToml).toContain('Authorization = "Bearer your-token"');
		expect(res.codexCli).toBe("codex mcp add notion --url https://mcp.notion.com/mcp");
	});

	it("parses Codex config.toml and round-trips cleanly", () => {
		const res = convertMcpConfig(SAMPLE_CODEX_TOML);
		expect(res.errors).toEqual([]);
		expect(res.detectedFormat).toBe("codex-toml");
		expect(res.servers[0]).toMatchObject({
			name: "context7",
			transport: "stdio",
			command: "npx",
			args: ["-y", "@upstash/context7-mcp"],
			env: { CONTEXT7_API_KEY: "your-api-key" },
		});
		expect(JSON.parse(res.claudeJson).mcpServers.context7.type).toBe("stdio");
	});

	it("parses Codex HTTP server with bearer_token_env_var and maps Cursor env interpolation", () => {
		const toml = `[mcp_servers.docs]
url = "https://api.example.com/mcp"
bearer_token_env_var = "DOCS_TOKEN"`;
		const res = convertMcpConfig(toml, "codex-toml");
		expect(res.errors).toEqual([]);
		expect(JSON.parse(res.claudeJson).mcpServers.docs.headers.Authorization).toBe("Bearer ${DOCS_TOKEN}");
		expect(JSON.parse(res.cursorJson).mcpServers.docs.headers.Authorization).toBe("Bearer ${env:DOCS_TOKEN}");
	});

	it("parses claude mcp add CLI commands for both stdio and http", () => {
		const stdio = convertMcpConfig(SAMPLE_CLAUDE_CLI);
		expect(stdio.errors).toEqual([]);
		expect(stdio.detectedFormat).toBe("claude-cli");
		expect(stdio.servers[0]).toMatchObject({
			name: "airtable",
			transport: "stdio",
			command: "npx",
			args: ["-y", "airtable-mcp-server"],
			env: { AIRTABLE_API_KEY: "your-key" },
		});

		const http = convertMcpConfig(
			`claude mcp add --transport http secure-api https://api.example.com/mcp --header "Authorization: Bearer tok"`,
		);
		expect(http.errors).toEqual([]);
		expect(http.servers[0]).toMatchObject({
			name: "secure-api",
			transport: "http",
			url: "https://api.example.com/mcp",
			headers: { Authorization: "Bearer tok" },
		});
	});

	it("reports a clear error for invalid JSON", () => {
		const res = convertMcpConfig("{ broken", "json");
		expect(res.servers).toEqual([]);
		expect(res.errors[0]).toMatch(/Invalid JSON/);
	});
});

describe("mcp-config-converter fixes", () => {
	it("converts Cursor ${env:NAME} placeholders to ${NAME} for Claude Code and Codex", () => {
		const input = JSON.stringify({
			mcpServers: {
				remote: {
					url: "https://api.example.com/mcp",
					headers: { Authorization: "Bearer ${env:MY_SERVICE_TOKEN}" },
				},
				local: { command: "node", args: ["${env:SCRIPT_DIR}/server.js"], env: { API_KEY: "${env:API_KEY}" } },
			},
		});
		const res = convertMcpConfig(input);
		expect(res.errors).toEqual([]);
		const claude = JSON.parse(res.claudeJson).mcpServers;
		expect(claude.remote.headers.Authorization).toBe("Bearer ${MY_SERVICE_TOKEN}");
		expect(claude.local.env.API_KEY).toBe("${API_KEY}");
		expect(claude.local.args).toEqual(["${SCRIPT_DIR}/server.js"]);
		expect(res.claudeCli).not.toContain("${env:");
		expect(res.codexToml).not.toContain("${env:");
		expect(res.codexToml).toContain('bearer_token_env_var = "MY_SERVICE_TOKEN"');
		// Cursor output keeps Cursor syntax
		expect(JSON.parse(res.cursorJson).mcpServers.local.env.API_KEY).toBe("${env:API_KEY}");
	});

	it("notes Cursor-only variables such as ${workspaceFolder}", () => {
		const res = convertMcpConfig(
			JSON.stringify({ mcpServers: { local: { command: "node", args: ["${workspaceFolder}/server.js", "${userHome}"] } } }),
		);
		expect(res.notes.some((n) => n.includes("${workspaceFolder}") && n.includes("${userHome}") && n.includes("Cursor-only"))).toBe(true);
		const plain = convertMcpConfig(SAMPLE_STDIO_JSON);
		expect(plain.notes.some((n) => n.includes("Cursor-only"))).toBe(false);
	});

	it("writes ${NAME} headers as Codex env_http_headers and preserves them on round trip", () => {
		const toml = `[mcp_servers.r]
url = "https://x/mcp"
[mcp_servers.r.env_http_headers]
X-Api-Key = "MY_KEY"`;
		const res = convertMcpConfig(toml, "codex-toml");
		expect(res.errors).toEqual([]);
		expect(res.codexToml).toContain("[mcp_servers.r.env_http_headers]");
		expect(res.codexToml).toContain('X-Api-Key = "MY_KEY"');
		expect(res.codexToml).not.toContain("[mcp_servers.r.http_headers]");
		expect(res.codexToml).not.toContain("${MY_KEY}");

		const claude = convertMcpConfig(
			JSON.stringify({ mcpServers: { r: { type: "http", url: "https://x/mcp", headers: { "X-Api-Key": "${MY_KEY}", "X-Static": "abc" } } } }),
		);
		expect(claude.codexToml).toContain("[mcp_servers.r.http_headers]\nX-Static = \"abc\"");
		expect(claude.codexToml).toContain("[mcp_servers.r.env_http_headers]\nX-Api-Key = \"MY_KEY\"");

		const cursor = convertMcpConfig(
			JSON.stringify({ mcpServers: { r: { url: "https://x/mcp", headers: { "X-Api-Key": "${env:MY_KEY}" } } } }),
		);
		expect(cursor.codexToml).toContain("[mcp_servers.r.env_http_headers]\nX-Api-Key = \"MY_KEY\"");
	});

	it("turns Authorization: Bearer ${NAME} into bearer_token_env_var for Codex", () => {
		const res = convertMcpConfig(
			JSON.stringify({ mcpServers: { r: { type: "http", url: "https://x/mcp", headers: { Authorization: "Bearer ${TOKEN}" } } } }),
		);
		expect(res.codexToml).toContain('bearer_token_env_var = "TOKEN"');
		expect(res.codexToml).not.toContain("Authorization");
	});

	it("does not duplicate a Codex bearer token as an Authorization header on round trip", () => {
		const toml = `[mcp_servers.figma]
url = "https://mcp.figma.com/mcp"
bearer_token_env_var = "FIGMA_OAUTH_TOKEN"
http_headers = { "X-Figma-Region" = "us-east-1" }`;
		const res = convertMcpConfig(toml, "codex-toml");
		expect(res.codexToml).toContain('bearer_token_env_var = "FIGMA_OAUTH_TOKEN"');
		expect(res.codexToml).toContain('X-Figma-Region = "us-east-1"');
		expect(res.codexToml).not.toContain("Authorization");
		// JSON outputs still carry the mapped placeholder
		expect(JSON.parse(res.claudeJson).mcpServers.figma.headers.Authorization).toBe("Bearer ${FIGMA_OAUTH_TOKEN}");
	});

	it("notes when a Codex cwd is dropped from Claude Code and Cursor output", () => {
		const res = convertMcpConfig('[mcp_servers.local]\ncommand = "node"\ncwd = "/srv/app"', "codex-toml");
		expect(res.codexToml).toContain('cwd = "/srv/app"');
		expect(res.claudeJson).not.toContain("cwd");
		expect(res.notes.some((n) => n.includes("cwd") && n.includes("dropped"))).toBe(true);
		expect(convertMcpConfig(SAMPLE_STDIO_JSON).notes.some((n) => n.includes("cwd"))).toBe(false);
	});

	it("converts Cursor env placeholders whose variable name contains a hyphen", () => {
		const res = convertMcpConfig(
			JSON.stringify({ mcpServers: { local: { command: "node", env: { API_KEY: "$" + "{env:api-key}" } } } }),
		);
		const claude = JSON.parse(res.claudeJson);
		expect(claude.mcpServers.local.env.API_KEY).toBe("$" + "{api-key}");
		const cursor = JSON.parse(res.cursorJson);
		expect(cursor.mcpServers.local.env.API_KEY).toBe("$" + "{env:api-key}");
	});

	it("writes Claude placeholders as Cursor env placeholders in command, args and url, and keeps Cursor path variables", () => {
		const res = convertMcpConfig(
			JSON.stringify({
				mcpServers: {
					st: { type: "stdio", command: "$" + "{BIN_DIR}/node", args: ["$" + "{SERVER_PATH}"], env: { HOME_DIR: "$" + "{userHome}" } },
					h: { type: "http", url: "$" + "{BASE_URL}/mcp" },
				},
			}),
		);
		const cursor = JSON.parse(res.cursorJson);
		expect(cursor.mcpServers.st.command).toBe("$" + "{env:BIN_DIR}/node");
		expect(cursor.mcpServers.st.args).toEqual(["$" + "{env:SERVER_PATH}"]);
		expect(cursor.mcpServers.st.env.HOME_DIR).toBe("$" + "{userHome}");
		expect(cursor.mcpServers.h.url).toBe("$" + "{env:BASE_URL}/mcp");
	});
});

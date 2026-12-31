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

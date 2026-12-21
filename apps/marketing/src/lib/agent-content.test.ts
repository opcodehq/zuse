import { describe, expect, it } from "vitest";
import { HOME_MARKDOWN, LLMS_TEXT, NOT_FOUND_MARKDOWN } from "./agent-content";

const MARKDOWN_LINK = /\[[^\]]+\]\(https?:\/\/[^)\s]+\)/;
const FILE_LIST_ITEM = /^- \[[^\]]+\]\(https?:\/\/[^)\s]+\)(: .+)?$/;

describe("agent-facing content", () => {
	it("publishes a substantial, structured Markdown homepage", () => {
		expect(HOME_MARKDOWN.length).toBeGreaterThan(1500);
		expect(HOME_MARKDOWN).toMatch(/^# Zuse/m);
		expect(HOME_MARKDOWN).toMatch(/^## How Zuse works/m);
		expect(HOME_MARKDOWN).toMatch(/^### 1\. Start a task/m);
		expect(HOME_MARKDOWN).toContain("/developers");
	});

	it("tells agents when to use Zuse and how to discover its contract", () => {
		expect(LLMS_TEXT).toMatch(/^### When to use Zuse/m);
		expect(LLMS_TEXT).toMatch(/^### How agents should interact/m);
		expect(LLMS_TEXT).toContain("/openapi.json");
		expect(LLMS_TEXT).toContain("/sitemap.xml");
	});

	it("follows the llmstxt.org format with markdown file-list links and a single H1", () => {
		expect(LLMS_TEXT).toMatch(/^# Zuse$/m);
		expect(LLMS_TEXT.match(/^# /gm)).toHaveLength(1);
		expect(LLMS_TEXT).toMatch(/^> Open source AI interns/m);
		expect(LLMS_TEXT).toContain("https://docs.zuse.sh/composer/interns");
		for (const heading of [
			"## Docs",
			"## Compare & alternatives",
			"## Product",
			"## Optional",
		]) {
			expect(LLMS_TEXT).toContain(heading);
		}

		const links = LLMS_TEXT.match(new RegExp(MARKDOWN_LINK, "g")) ?? [];
		expect(links.length).toBeGreaterThanOrEqual(1);

		for (const path of [
			"/blog/t3-code-alternative",
			"/blog/conductor-alternative",
			"/blog/capy-alternative",
			"/blog/devin-alternatives",
			"/blog/synara-alternative",
			"/blog/jules-alternative",
			"/blog/switch-coding-agents-mid-task",
			"/blog/clean-up-agent-worktrees",
			"/blog/vibe-kanban-alternative",
			"/blog/claude-squad-alternative",
			"/blog/best-claude-code-gui",
			"/blog/open-source-coding-agent-orchestrators",
			"/blog/run-multiple-claude-code-agents-in-parallel",
			"/blog/claude-code-on-your-phone",
			"/blog/codex-desktop-app-linux-windows",
			"/cloud-coding-agents",
			"/pricing",
			"/developers",
			"/openapi.json",
			"/sitemap.xml",
			"/home.md",
			"/llms-full.txt",
			"/download",
			"/changelog",
			"/blog",
		]) {
			expect(LLMS_TEXT).toContain(path);
		}
		expect(LLMS_TEXT).toContain("https://docs.zuse.sh/start");
		expect(LLMS_TEXT).toContain("https://docs.zuse.sh/how-to/cloud-plans-billing");
		expect(LLMS_TEXT).toContain(
			"https://docs.zuse.sh/how-to/resume-with-another-provider",
		);
		expect(LLMS_TEXT).toContain("https://github.com/opcodehq/zuse");

		const listItems = LLMS_TEXT.split("\n").filter((line) =>
			line.startsWith("- ["),
		);
		expect(listItems.length).toBeGreaterThanOrEqual(1);
		for (const line of listItems) {
			expect(line).toMatch(FILE_LIST_ITEM);
		}
	});

	it("gives agents recovery links in a Markdown 404", () => {
		expect(NOT_FOUND_MARKDOWN).toMatch(/^# 404/m);
		for (const path of ["/sitemap.xml", "/llms.txt", "/developers"]) {
			expect(NOT_FOUND_MARKDOWN).toContain(path);
		}
	});
});

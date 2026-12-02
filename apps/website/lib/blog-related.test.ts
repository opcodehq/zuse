import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { getRelatedPosts, type RelatablePost } from "./blog-related";

const post = (
	slug: string,
	category: string,
	day: number,
	related?: string[],
): RelatablePost => ({
	url: `/blog/${slug}`,
	data: { category, date: new Date(2026, 0, day), related },
});

describe("getRelatedPosts", () => {
	const pages = [
		post("a", "Guide", 1, ["d", "missing", "b"]),
		post("b", "Guide", 2),
		post("c", "Note", 3),
		post("d", "Note", 4),
		post("e", "Guide", 5),
	];

	it("puts curated posts first, skips unknown slugs, then fills by category and recency", () => {
		expect(getRelatedPosts("/blog/a", pages).map((p) => p.url)).toEqual([
			"/blog/d",
			"/blog/b",
			"/blog/e",
		]);
	});

	it("never returns the current post and honours the limit", () => {
		const urls = getRelatedPosts("/blog/a", pages, 2).map((p) => p.url);
		expect(urls).toHaveLength(2);
		expect(urls).not.toContain("/blog/a");
	});

	it("falls back to the category and recency order without curated slugs", () => {
		expect(getRelatedPosts("/blog/b", pages).map((p) => p.url)).toEqual([
			"/blog/e",
			"/blog/a",
			"/blog/d",
		]);
	});
});

describe("blog frontmatter related slugs", () => {
	const dir = join(import.meta.dirname, "..", "content", "blog");
	const files = readdirSync(dir).filter((file) => file.endsWith(".mdx"));
	const slugs = new Set(files.map((file) => file.replace(/\.mdx$/, "")));
	const relatedOf = (file: string) => {
		const match = readFileSync(join(dir, file), "utf8").match(
			/^related: (\[.*\])$/m,
		);
		return match ? (JSON.parse(match[1]) as string[]) : [];
	};

	const restored = [
		"open-source-cloud-agents.mdx",
		"best-cloud-coding-agents.mdx",
		"amp-vs-zuse.mdx",
		"cursor-cloud-agents-vs-zuse.mdx",
		"zuse-vs-devin.mdx",
		"openhands-vs-zuse.mdx",
		"open-source-coding-agent-alternative.mdx",
		"run-cloud-coding-agents-on-your-claude-chatgpt-plan.mdx",
	];

	it("lists only existing, distinct posts when a related list is set", () => {
		for (const file of files) {
			const slug = file.replace(/\.mdx$/, "");
			const related = relatedOf(file);
			if (related.length === 0) continue;
			expect(related.length, slug).toBeGreaterThan(0);
			expect(related.length, slug).toBeLessThanOrEqual(3);
			expect(new Set(related).size, slug).toBe(related.length);
			expect(related, slug).not.toContain(slug);
			for (const target of related)
				expect(slugs.has(target), target).toBe(true);
		}
	});

	it("curates three related posts on the restored comparison guides", () => {
		for (const file of restored) {
			const related = relatedOf(file);
			expect(related, file).toHaveLength(3);
		}
	});
});

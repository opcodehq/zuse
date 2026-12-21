import { describe, expect, it } from "vitest";
import { llmsText } from "./agent-content";
import { postMarkdown } from "./post-markdown";
import { rssXml } from "./rss";
import { readBlogPosts, readFeaturePosts } from "./test-support/blog-posts";

const post = (body: string) => ({
	id: "sample",
	body,
	data: { title: "Sample", description: "A sample.", date: new Date("2026-12-01"), authorName: "Zuse team", faq: [{ q: "Why?", a: "Because." }] },
});

describe("post Markdown", () => {
	it("says in Markdown what the kit components show", () => {
		const text = postMarkdown(
			post(`import TickGrid from "x";

<TickGrid
	label="Where it runs"
	columns={["A", "Zuse"]}
	rows={[
		{ name: "Note: Mac, ]", cells: [{ state: "part", note: "Pro plan" }, "yes"] },
	]}
/>

<Callout title="Careful">

Read [this](/blog/other).

</Callout>

<SomeFigure client:visible />`),
		);
		expect(text).toContain("| Where it runs | A | Zuse |\n| --- | --- | --- |\n| Note: Mac, ] | Partly (Pro plan) | Yes |");
		expect(text).toContain("**Careful**\n\nRead [this](https://www.zuse.sh/blog/other).");
		expect(text).toContain("*(Figure: see https://www.zuse.sh/blog/sample)*");
		expect(text).toContain("## Questions\n\n### Why?\n\nBecause.");
		expect(text).not.toContain("import ");
	});

	it("leaves fenced code alone", () => {
		const code = '```js\nimport a from "a";\n<Thing />\n```';
		expect(postMarkdown(post(`Text\n\n${code}\n\nMore`))).toContain(code);
	});

	it("converts every real post without leaving components behind", () => {
		for (const real of readBlogPosts()) {
			const prose = postMarkdown(real).replace(/^(```|~~~)[\s\S]*?^\1[ \t]*$/gm, "");
			expect(prose, real.id).not.toMatch(/^(<\/?[A-Z]|import .* from )/m);
			expect(prose, real.id).not.toContain("undefined");
		}
		for (const real of readFeaturePosts()) {
			const prose = postMarkdown(real, "/features").replace(/^(```|~~~)[\s\S]*?^\1[ \t]*$/gm, "");
			expect(prose, real.id).not.toMatch(/^(<\/?[A-Z]|import .* from )/m);
			expect(prose, real.id).not.toContain("undefined");
		}
	});
});

describe("post listings", () => {
	const posts = readBlogPosts();
	const own = posts.filter((p) => !p.data.canonicalUrl);

	it("lists every post in llms.txt and the feed, except ones canonical elsewhere", () => {
		const llms = llmsText(posts);
		const feed = rssXml(posts);
		for (const { id } of own) {
			expect(llms).toContain(`/blog/${id}.md)`);
			expect(feed).toContain(`/blog/${id}</link>`);
		}
		expect(feed.match(/<item>/g)).toHaveLength(own.length);
	});
});

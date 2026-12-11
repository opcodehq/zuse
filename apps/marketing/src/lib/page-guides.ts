import type { Section } from "@/lib/pages";

/**
 * Longer reading for a product or use-case page: a blog post or a docs guide
 * that goes deeper than the page does. The blog and the docs are in English,
 * so these show on the English page only, and the text lives here rather than
 * in the translated page copy.
 */
export interface PageGuide {
	kind: "Blog" | "Docs";
	title: string;
	blurb: string;
	href: string;
}

export const PAGE_GUIDES: Partial<Record<`${Section}/${string}`, PageGuide[]>> = {
	"product/parallel-agents": [
		{
			kind: "Blog",
			title: "Parallel agents, without collisions",
			blurb: "A worktree per task, shared checkouts only for review, and one place where the work comes together.",
			href: "/blog/parallel-agents-without-collisions",
		},
		{
			kind: "Docs",
			title: "Run tasks in parallel with worktrees",
			blurb: "Give each local task its own checkout and branch, step by step.",
			href: "https://docs.zuse.sh/how-to/local-parallel-worktrees",
		},
	],
	"product/handoff": [
		{
			kind: "Blog",
			title: "Switch from Claude Code to Codex mid-task",
			blurb: "What carries over, what doesn't, and how to do it with plain Git.",
			href: "/blog/switch-coding-agents-mid-task",
		},
		{
			kind: "Docs",
			title: "Resume with another provider",
			blurb: "Step by step: keep going after a usage limit, and what stays with the old provider.",
			href: "https://docs.zuse.sh/how-to/resume-with-another-provider",
		},
	],
};

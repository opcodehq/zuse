import { LLMS_TEXT } from "@/lib/agent-content";
import { AGENT_ROWS, CHECKED_ON_LABEL, directoryMetaDescription } from "@/lib/cloud-agents";
import { PRICING_PLANS } from "@/lib/pricing";
import { siteConfig } from "@/lib/seo";

/** The frontmatter llms-full.txt lists for a Journal post. */
export interface LlmsPost {
	id: string;
	data: { title: string; date: Date; updated?: Date; canonicalUrl?: string };
}

const iso = (value: Date | undefined) => {
	const ms = value?.getTime();
	return ms ? new Date(ms).toISOString().slice(0, 10) : "";
};

/** /llms.txt plus pricing, the agents directory and every Journal post. */
export function llmsFullText(posts: readonly LlmsPost[]): string {
	const journal = posts
		// Posts that defer to a canonical page elsewhere are listed there instead.
		.filter((post) => !post.data.canonicalUrl)
		// File order first, then newest first: the order the previous site listed them in.
		.toSorted((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
		.toSorted((a, b) => (b.data.date?.getTime() ?? 0) - (a.data.date?.getTime() ?? 0))
		.map((post) => {
			const published = iso(post.data.date);
			const updated = iso(post.data.updated);
			const stamp = [published, updated && updated !== published ? `updated ${updated}` : ""]
				.filter(Boolean)
				.join(", ");
			return `- [${post.data.title}](${siteConfig.url}/blog/${post.id})${stamp ? ` (${stamp})` : ""}`;
		})
		.join("\n");

	const plans = PRICING_PLANS.map(
		(plan) => `### ${plan.name}\n\n${plan.price} ${plan.period}. ${plan.offer.description}`,
	).join("\n\n");

	const directory = AGENT_ROWS.filter((row) => row.verification === "hand")
		.map((row) => {
			const price = row.pricing?.headline ?? "—";
			return `- [${row.name}](${row.url}) — ${row.category}; ${price}`;
		})
		.join("\n");

	return `${LLMS_TEXT}

## Extended pricing

${plans}

## Cloud coding agents directory

${directoryMetaDescription(AGENT_ROWS.length)} Full table: [Compare cloud coding agents](${siteConfig.url}/cloud-coding-agents) (updated ${CHECKED_ON_LABEL}).

Products with fuller pricing and feature detail:

${directory}

The comparison table also includes products listed from public GitHub data.

## Journal

${journal}
`;
}

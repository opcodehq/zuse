import { LLMS_TEXT } from "@/lib/agent-content";
import { AGENT_ROWS, CHECKED_ON_LABEL, directoryMetaDescription } from "@/lib/cloud-agents";
import { PRICING_PLANS } from "@/lib/pricing";
import { siteConfig } from "@/lib/seo";
import { blog } from "@/lib/source";

function llmsFullText(): string {
	const time = (value: Date | string | undefined) => {
		if (!value) return 0;
		const date = value instanceof Date ? value : new Date(value);
		const ms = date.getTime();
		return Number.isNaN(ms) ? 0 : ms;
	};
	const iso = (value: Date | string | undefined) => {
		const ms = time(value);
		return ms ? new Date(ms).toISOString().slice(0, 10) : "";
	};
	const posts = blog
		.getPages()
		// Posts that defer to a canonical page elsewhere are listed there instead.
		.filter((page) => !page.data.canonicalUrl)
		.toSorted((a, b) => time(b.data.date) - time(a.data.date))
		.map((page) => {
			const published = iso(page.data.date);
			const updated = iso(page.data.updated);
			const stamp = [
				published,
				updated && updated !== published ? `updated ${updated}` : "",
			]
				.filter(Boolean)
				.join(", ");
			return `- [${page.data.title}](${siteConfig.url}${page.url})${stamp ? ` (${stamp})` : ""}`;
		})
		.join("\n");

	const plans = PRICING_PLANS.map(
		(plan) =>
			`### ${plan.name}\n\n${plan.price} ${plan.period}. ${plan.offer.description}`,
	).join("\n\n");

	const hand = AGENT_ROWS.filter((row) => row.verification === "hand");
	const directory = hand
		.map((row) => {
			const price = row.pricing?.headline ?? "—";
			return `- [${row.name}](${row.url}) — ${row.category}; ${price}`;
		})
		.join("\n");

	return `${LLMS_TEXT}

## Extended pricing

${plans}

## Cloud coding agents directory

${directoryMetaDescription(AGENT_ROWS.length)} Full table: [Compare cloud coding agents](${siteConfig.url}/cloud-coding-agents) (checked ${CHECKED_ON_LABEL}).

Hand-checked rows:

${directory}

GitHub-sourced rows on that page are included in the table; this file lists the hand-checked products only so claims stay tied to sources we opened.

## Journal

${posts}
`;
}

export function GET() {
	return new Response(llmsFullText(), {
		headers: {
			"Cache-Control": "public, max-age=0, s-maxage=3600",
			"Content-Type": "text/markdown; charset=utf-8",
			Vary: "Accept",
		},
	});
}

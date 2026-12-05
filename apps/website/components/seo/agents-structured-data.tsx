import type { AgentRow } from "@/lib/cloud-agents";
import { CHECKED_ON } from "@/lib/cloud-agents";
import { siteConfig } from "@/lib/seo";
import { GITHUB_URL } from "@/lib/site";

/** The comparison table is published from this repository, which is AGPL-3.0-only. */
export const DATASET_LICENSE_URL = `${GITHUB_URL}/blob/main/LICENSE`;

type AgentsStructuredDataInput = {
	rows: Array<Pick<AgentRow, "name" | "url">>;
	path: string;
	title: string;
	description: string;
};

/** ItemList + Dataset JSON-LD for the cloud coding agents directory. */
export function createAgentsStructuredData({
	rows,
	path,
	title,
	description,
}: AgentsStructuredDataInput) {
	const url = new URL(path, siteConfig.url).toString();
	return {
		"@context": "https://schema.org",
		"@graph": [
			{
				"@type": "Dataset",
				"@id": `${url}#dataset`,
				name: title,
				description,
				url,
				license: DATASET_LICENSE_URL,
				dateModified: CHECKED_ON,
				creator: {
					"@type": "Organization",
					name: siteConfig.name,
					url: siteConfig.url,
				},
				isAccessibleForFree: true,
				variableMeasured: [
					"Agents supported",
					"Hosted cloud agents",
					"Remote or self-hosted agents",
					"Parallel agents",
					"Bring your own subscription or key",
					"MCP",
					"Plugins",
					"Open source license",
					"Platforms",
					"Price",
					"Reputation score",
				],
			},
			{
				"@type": "ItemList",
				"@id": `${url}#list`,
				name: title,
				numberOfItems: rows.length,
				itemListElement: rows.map((row, i) => ({
					"@type": "ListItem",
					position: i + 1,
					name: row.name,
					url: row.url,
				})),
			},
		],
	};
}

export function AgentsStructuredData({
	rows,
	path,
	title,
	description,
}: {
	rows: AgentRow[];
	path: string;
	title: string;
	description: string;
}) {
	return (
		<script
			type="application/ld+json"
			// biome-ignore lint/security/noDangerouslySetInnerHtml: static JSON-LD
			dangerouslySetInnerHTML={{
				__html: JSON.stringify(
					createAgentsStructuredData({ rows, path, title, description }),
				).replace(/</g, "\\u003c"),
			}}
		/>
	);
}

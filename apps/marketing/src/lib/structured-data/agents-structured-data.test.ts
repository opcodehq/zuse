import { describe, expect, it } from "vitest";
import { CHECKED_ON } from "@/lib/cloud-agents";
import {
	createAgentsStructuredData,
	DATASET_LICENSE_URL,
} from "./agents-structured-data";

const rows = [
	{ name: "Zuse", url: "https://www.zuse.sh" },
	{ name: "Devin", url: "https://devin.ai" },
];

describe("createAgentsStructuredData", () => {
	const data = createAgentsStructuredData({
		rows,
		path: "/cloud-coding-agents",
		title: "Cloud coding agents, compared",
		description: "A comparison of cloud coding agents.",
	});
	const dataset = data["@graph"].find((node) => node["@type"] === "Dataset");
	const list = data["@graph"].find((node) => node["@type"] === "ItemList");

	it("adds the repository license to the Dataset, with the recommended fields", () => {
		expect(DATASET_LICENSE_URL).toBe(
			"https://github.com/opcodehq/zuse/blob/main/LICENSE",
		);
		expect(dataset).toMatchObject({
			"@type": "Dataset",
			"@id": "https://www.zuse.sh/cloud-coding-agents#dataset",
			name: "Cloud coding agents, compared",
			description: "A comparison of cloud coding agents.",
			url: "https://www.zuse.sh/cloud-coding-agents",
			license: DATASET_LICENSE_URL,
			dateModified: CHECKED_ON,
			isAccessibleForFree: true,
			creator: {
				"@type": "Organization",
				name: "Zuse",
				url: "https://www.zuse.sh",
			},
		});
		expect(dataset?.variableMeasured).toEqual(
			expect.arrayContaining([
				"Hosted cloud agents",
				"Parallel agents",
				"Price",
			]),
		);
	});

	it("lists each compared tool in the ItemList", () => {
		expect(list).toMatchObject({
			"@type": "ItemList",
			"@id": "https://www.zuse.sh/cloud-coding-agents#list",
			name: "Cloud coding agents, compared",
			numberOfItems: 2,
			itemListElement: [
				{
					"@type": "ListItem",
					position: 1,
					name: "Zuse",
					url: "https://www.zuse.sh",
				},
				{
					"@type": "ListItem",
					position: 2,
					name: "Devin",
					url: "https://devin.ai",
				},
			],
		});
	});

	it("points a localized page at its own Dataset URL, with the same license", () => {
		const localized = createAgentsStructuredData({
			rows,
			path: "/zh-Hans/cloud-coding-agents",
			title: "云端编程智能体对比",
			description: "云端编程智能体对比目录。",
		});
		const localizedDataset = localized["@graph"].find(
			(node) => node["@type"] === "Dataset",
		);
		expect(localizedDataset).toMatchObject({
			"@id": "https://www.zuse.sh/zh-Hans/cloud-coding-agents#dataset",
			url: "https://www.zuse.sh/zh-Hans/cloud-coding-agents",
			license: DATASET_LICENSE_URL,
			name: "云端编程智能体对比",
		});
	});
});

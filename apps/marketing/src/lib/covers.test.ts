import { describe, expect, it } from "vitest";
import { DESKTOP_ICONS } from "@/components/app-demo/desktop-icons";
import { coverFor } from "./covers";

describe("blog covers", () => {
	it("draws every label and category with a pixel-art glyph", () => {
		const labels = ["Comparison", "Workflow", "Security", "Git", "Cloud", "Unknown"];
		for (const category of ["Guide", "Note", "News"] as const) {
			for (const name of labels) {
				const cover = coverFor({ id: name, category, labels: [{ name }] });
				expect(DESKTOP_ICONS[cover.icon]).toContain("crispEdges");
			}
		}
	});

	it("is stable per post", () => {
		const post = { id: "an-idle-agent-should-cost-nothing", category: "Note" as const };
		expect(coverFor(post)).toEqual(coverFor(post));
	});
});

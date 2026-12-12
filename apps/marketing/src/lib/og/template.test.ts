import { describe, expect, it } from "vitest";
import { getOgPath } from "./paths";
import { OG_SIZES, ogTitleSize } from "./template";

describe("blog share images", () => {
	it("keeps the image URL and size stable", () => {
		expect(getOgPath("conductor-alternative")).toBe("/blog/conductor-alternative/og.png");
		expect(OG_SIZES).toEqual({ og: { width: 1200, height: 630 } });
	});

	it("steps the title size down as titles get longer", () => {
		const sizes = [20, 50, 70, 120].map((n) => ogTitleSize("x".repeat(n)));
		expect(sizes).toEqual([...sizes].sort((a, b) => b - a));
		expect(new Set(sizes).size).toBe(4);
	});
});

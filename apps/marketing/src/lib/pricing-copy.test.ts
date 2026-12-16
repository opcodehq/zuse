import { describe, expect, it } from "vitest";
import { bestMonthlyPlan } from "@/components/demos/MinutesCalculator";
import { PRICING_PLANS } from "./pricing";
import { PRICING_COPY } from "./pricing-copy";

describe("public cloud pricing", () => {
	it.each([
		[160, "Cloud", 20],
		[400, "Cloud Max", 50],
		[800, "Cloud Max 2x", 100],
		[1600, "Cloud Max 4x", 200],
		[1680, "Cloud Max 4x", 210],
	] as const)("estimates %i vCPU-hours", (hours, name, total) => {
		expect(bestMonthlyPlan(hours * 60)).toMatchObject({ name, total });
	});

	it.each(Object.entries(PRICING_COPY))("shows shared vCPU-hours and both sizes in %s", (_, copy) => {
		const [, cloud, max] = copy.plans;
		const numbers = (text: string) => text.match(/\d+/g)?.map(Number);
		for (const [feature, hours] of [[cloud.features[0], 8], [cloud.features[1], 160], [max.features[0], 400]] as const) {
			expect(feature).toContain("vCPU");
			expect(numbers(feature)).toEqual([hours, hours / 4, hours / 8]);
		}
		expect(numbers(cloud.features[2])).toEqual([4, 16, 8, 32]);
		expect(max.features[1]).toBe(cloud.features[2]);
		expect(copy.plans.map(p => p.name)).toEqual(PRICING_PLANS.map(p => p.name));
		expect(copy.columns.slice(0, -1)).toEqual(copy.plans.map(p => p.name));
		for (const row of copy.comparison) expect(row).toHaveLength(7);
		expect(copy.comparison[0][2]).toBe("160");
		expect(numbers(copy.comparison[2][2])).toEqual([8, 32]);
		for (const [i, hours] of [400, 800, 1600].entries()) {
			const plan = copy.plans[i + 2];
			const formatted = hours.toLocaleString(copy.calculator.numberLocale);
			expect(numbers(plan.price)).toEqual([hours / 8]);
			expect(PRICING_PLANS[i + 2].offer.amount).toBe(String(hours / 8));
			expect(plan.cta).toContain(plan.name);
			expect(numbers(plan.features[0].replace(formatted, String(hours)))).toEqual([hours, hours / 4, hours / 8]);
			expect(plan.features.slice(1)).toEqual(max.features.slice(1));
			expect(copy.comparison[0][i + 3]).toBe(formatted);
			for (const row of copy.comparison.slice(1)) expect(row[i + 3]).toBe(row[3]);
		}
		expect(copy.calculator.unit).toContain("vCPU");
		expect(copy.costs[1].body).toMatch(/0[.,]50/);
	});
});

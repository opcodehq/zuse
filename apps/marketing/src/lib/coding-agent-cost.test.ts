import { describe, expect, it } from "vitest";
import { calculateAgentCosts, clampTeamSize } from "./coding-agent-cost";
import { CODING_AGENT_VENDORS } from "./coding-agent-pricing";

describe("coding-agent-cost", () => {
	it("every plan in CODING_AGENT_VENDORS has an official https sourceUrl", () => {
		for (const vendor of CODING_AGENT_VENDORS) {
			expect(vendor.pricingUrl.startsWith("https://")).toBe(true);
			for (const plan of vendor.plans) {
				expect(plan.sourceUrl.startsWith("https://")).toBe(true);
				expect(plan.monthlyUsd).toBeGreaterThanOrEqual(0);
			}
		}
	});

	it("calculates per-seat monthly and annual rates accurately", () => {
		const monthly = calculateAgentCosts(5, "monthly", [
			{ vendorId: "claude", planId: "claude-team-standard" },
			{ vendorId: "zuse", planId: "zuse-cloud" },
		]);
		expect(monthly.totalMonthlyUsd).toBe(5 * 25 + 5 * 20);
		expect(monthly.perDeveloperMonthlyUsd).toBe(45);
		expect(monthly.totalAnnualUsd).toBe(225 * 12);

		const annual = calculateAgentCosts(5, "annual", [
			{ vendorId: "claude", planId: "claude-team-standard" },
			{ vendorId: "zuse", planId: "zuse-cloud" },
		]);
		expect(annual.items[0].usedAnnualRate).toBe(true);
		expect(annual.items[1].usedAnnualRate).toBe(false);
		expect(annual.totalMonthlyUsd).toBe(5 * 20 + 5 * 20);
	});

	it("handles flat-team pricing (Devin Teams) without multiplying by seat count and warns over 100 seats", () => {
		const small = calculateAgentCosts(10, "monthly", [{ vendorId: "devin", planId: "devin-teams" }]);
		expect(small.totalMonthlyUsd).toBe(80);
		expect(small.perDeveloperMonthlyUsd).toBe(8);
		expect(small.items[0].warnings).toEqual([]);

		const large = calculateAgentCosts(120, "monthly", [{ vendorId: "devin", planId: "devin-teams" }]);
		expect(large.totalMonthlyUsd).toBe(80);
		expect(large.items[0].warnings[0]).toContain("100 seats");
	});

	it("clamps team size to 1..200", () => {
		expect(clampTeamSize(0)).toBe(1);
		expect(clampTeamSize(-5)).toBe(1);
		expect(clampTeamSize(999)).toBe(200);
	});
});

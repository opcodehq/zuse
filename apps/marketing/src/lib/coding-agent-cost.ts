import { CODING_AGENT_VENDORS, type AgentPlan, type AgentVendor } from "./coding-agent-pricing";

export type BillingCycle = "monthly" | "annual";

export interface SelectedPlan {
	vendorId: string;
	planId: string;
}

export interface LineItem {
	vendor: AgentVendor;
	plan: AgentPlan;
	unitMonthlyUsd: number;
	usedAnnualRate: boolean;
	teamMonthlyUsd: number;
	perDeveloperMonthlyUsd: number;
	warnings: string[];
}

export interface CostEstimate {
	teamSize: number;
	billingCycle: BillingCycle;
	items: LineItem[];
	totalMonthlyUsd: number;
	totalAnnualUsd: number;
	perDeveloperMonthlyUsd: number;
}

export const MAX_TEAM_SIZE = 200;

export function clampTeamSize(raw: number): number {
	if (!Number.isFinite(raw)) return 1;
	return Math.max(1, Math.min(MAX_TEAM_SIZE, Math.floor(raw)));
}

export function calculateAgentCosts(
	teamSizeInput: number,
	billingCycle: BillingCycle,
	selections: readonly SelectedPlan[],
): CostEstimate {
	const teamSize = clampTeamSize(teamSizeInput);
	const items: LineItem[] = [];

	for (const sel of selections) {
		const vendor = CODING_AGENT_VENDORS.find((v) => v.id === sel.vendorId);
		const plan = vendor?.plans.find((p) => p.id === sel.planId);
		if (!vendor || !plan) continue;

		const usedAnnualRate = billingCycle === "annual" && plan.annualMonthlyUsd !== undefined;
		const unitMonthlyUsd = usedAnnualRate ? plan.annualMonthlyUsd! : plan.monthlyUsd;
		const teamMonthlyUsd = plan.billingModel === "flat-team" ? unitMonthlyUsd : unitMonthlyUsd * teamSize;
		const perDeveloperMonthlyUsd = teamMonthlyUsd / teamSize;

		const warnings: string[] = [];
		if (plan.minSeats && teamSize < plan.minSeats) {
			warnings.push(`${vendor.name} ${plan.name} requires at least ${plan.minSeats} seats.`);
		}
		if (plan.maxSeats && teamSize > plan.maxSeats) {
			warnings.push(`${vendor.name} ${plan.name} covers up to ${plan.maxSeats} seats; larger teams need an Enterprise plan.`);
		}

		items.push({
			vendor,
			plan,
			unitMonthlyUsd,
			usedAnnualRate,
			teamMonthlyUsd,
			perDeveloperMonthlyUsd,
			warnings,
		});
	}

	const totalMonthlyUsd = items.reduce((sum, item) => sum + item.teamMonthlyUsd, 0);
	const totalAnnualUsd = totalMonthlyUsd * 12;
	const perDeveloperMonthlyUsd = totalMonthlyUsd / teamSize;

	return {
		teamSize,
		billingCycle,
		items,
		totalMonthlyUsd,
		totalAnnualUsd,
		perDeveloperMonthlyUsd,
	};
}

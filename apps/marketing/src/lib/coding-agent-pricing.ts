/**
 * Official subscription list prices (USD, before taxes) for coding agents.
 * Every price carries its vendor pricing page URL. Usage-based overages,
 * API token bills, and extra credit top-ups are intentionally excluded.
 */

export type BillingModel = "per-seat" | "flat-team";

export interface AgentPlan {
	id: string;
	name: string;
	/** Monthly list price in USD when billed monthly. */
	monthlyUsd: number;
	/** Monthly-equivalent USD price when billed annually, if the vendor publishes one. */
	annualMonthlyUsd?: number;
	billingModel: BillingModel;
	/** Optional seat cap (e.g. Devin Teams covers up to 100 members). */
	maxSeats?: number;
	/** Optional minimum seats (e.g. Claude Team is for 2 to 150). */
	minSeats?: number;
	note: string;
	sourceUrl: string;
}

export interface AgentVendor {
	id: string;
	name: string;
	category: "agent-subscription" | "workspace-cloud";
	summary: string;
	pricingUrl: string;
	plans: AgentPlan[];
}

export const CODING_AGENT_VENDORS: readonly AgentVendor[] = [
	{
		id: "claude",
		name: "Claude (Claude Code)",
		category: "agent-subscription",
		summary: "Anthropic plans that include Claude Code.",
		pricingUrl: "https://claude.com/pricing",
		plans: [
			{
				id: "claude-pro",
				name: "Pro",
				monthlyUsd: 20,
				annualMonthlyUsd: 17,
				billingModel: "per-seat",
				note: "$20/mo monthly, or $17/mo billed annually ($200/yr).",
				sourceUrl: "https://claude.com/pricing",
			},
			{
				id: "claude-max",
				name: "Max",
				monthlyUsd: 100,
				billingModel: "per-seat",
				note: "5x Pro usage every 5 hours and every week; includes $100/mo API credits.",
				sourceUrl: "https://claude.com/pricing",
			},
			{
				id: "claude-ultra",
				name: "Ultra",
				monthlyUsd: 200,
				billingModel: "per-seat",
				note: "10x Pro weekly usage, no 5-hour limit for verified accounts; includes $200/mo API credits.",
				sourceUrl: "https://claude.com/pricing",
			},
			{
				id: "claude-team-standard",
				name: "Team (Standard seat)",
				monthlyUsd: 25,
				annualMonthlyUsd: 20,
				billingModel: "per-seat",
				minSeats: 2,
				maxSeats: 150,
				note: "Teams of 2–150. $25/seat/mo monthly, or $20/seat/mo billed annually.",
				sourceUrl: "https://claude.com/pricing",
			},
			{
				id: "claude-team-premium",
				name: "Team (Premium seat)",
				monthlyUsd: 125,
				annualMonthlyUsd: 100,
				billingModel: "per-seat",
				minSeats: 2,
				maxSeats: 150,
				note: "Teams of 2–150, 5x Standard usage. $125/seat/mo monthly, or $100/seat/mo billed annually.",
				sourceUrl: "https://claude.com/pricing",
			},
		],
	},
	{
		id: "chatgpt-codex",
		name: "ChatGPT (Codex)",
		category: "agent-subscription",
		summary: "OpenAI plans that include Codex on desktop, web and CLI.",
		pricingUrl: "https://chatgpt.com/pricing",
		plans: [
			{
				id: "chatgpt-plus",
				name: "Plus",
				monthlyUsd: 20,
				billingModel: "per-seat",
				note: "Individual plan with expanded Codex access.",
				sourceUrl: "https://chatgpt.com/pricing",
			},
			{
				id: "chatgpt-pro-100",
				name: "Pro 100",
				monthlyUsd: 100,
				billingModel: "per-seat",
				note: "Entry Pro tier; includes $100/mo API credits.",
				sourceUrl: "https://chatgpt.com/pricing",
			},
			{
				id: "chatgpt-pro-200",
				name: "Pro 200",
				monthlyUsd: 200,
				billingModel: "per-seat",
				note: "Mid Pro tier; includes $200/mo API credits.",
				sourceUrl: "https://chatgpt.com/pricing",
			},
			{
				id: "chatgpt-pro-500",
				name: "Pro 500",
				monthlyUsd: 500,
				billingModel: "per-seat",
				note: "Top Pro tier; includes $500/mo API credits.",
				sourceUrl: "https://chatgpt.com/pricing",
			},
			{
				id: "chatgpt-business-standard",
				name: "Business (Standard seat)",
				monthlyUsd: 25,
				annualMonthlyUsd: 20,
				billingModel: "per-seat",
				maxSeats: 200,
				note: "1–200 seats. $25/user/mo monthly, or $20/user/mo billed annually.",
				sourceUrl: "https://help.openai.com/en/articles/8792828-chatgpt-business-overview",
			},
			{
				id: "chatgpt-business-premium",
				name: "Business (Premium seat)",
				monthlyUsd: 125,
				annualMonthlyUsd: 100,
				billingModel: "per-seat",
				maxSeats: 200,
				note: "1–200 seats, higher ChatGPT and Codex limits. $125/user/mo monthly, or $100/user/mo billed annually.",
				sourceUrl: "https://help.openai.com/en/articles/8792828-chatgpt-business-overview",
			},
		],
	},
	{
		id: "github-copilot",
		name: "GitHub Copilot",
		category: "agent-subscription",
		summary: "IDE, CLI, and cloud coding agent plans from GitHub.",
		pricingUrl: "https://github.com/features/copilot/plans",
		plans: [
			{
				id: "copilot-free",
				name: "Free",
				monthlyUsd: 0,
				billingModel: "per-seat",
				note: "2,000 completions/mo and limited chat and agent usage.",
				sourceUrl: "https://github.com/features/copilot/plans",
			},
			{
				id: "copilot-pro",
				name: "Pro",
				monthlyUsd: 10,
				billingModel: "per-seat",
				note: "$10/user/mo; includes $15 monthly total AI credits.",
				sourceUrl: "https://github.com/features/copilot/plans",
			},
			{
				id: "copilot-pro-plus",
				name: "Pro+",
				monthlyUsd: 39,
				billingModel: "per-seat",
				note: "$39/user/mo; includes $70 monthly total AI credits.",
				sourceUrl: "https://github.com/features/copilot/plans",
			},
			{
				id: "copilot-max",
				name: "Max",
				monthlyUsd: 100,
				billingModel: "per-seat",
				note: "$100/user/mo; includes $200 monthly total AI credits.",
				sourceUrl: "https://github.com/features/copilot/plans",
			},
			{
				id: "copilot-business",
				name: "Business",
				monthlyUsd: 19,
				billingModel: "per-seat",
				note: "$19/user/mo; 1,900 pooled AI credits per user/mo.",
				sourceUrl: "https://docs.github.com/en/copilot/concepts/billing-and-usage/organizations-and-enterprises/seats-and-billing-cycles",
			},
			{
				id: "copilot-enterprise",
				name: "Enterprise",
				monthlyUsd: 39,
				billingModel: "per-seat",
				note: "$39/user/mo (requires GitHub Enterprise Cloud); 3,900 pooled AI credits per user/mo.",
				sourceUrl: "https://docs.github.com/en/copilot/concepts/billing-and-usage/organizations-and-enterprises/seats-and-billing-cycles",
			},
		],
	},
	{
		id: "grok-build",
		name: "Grok Build (Cursor)",
		category: "agent-subscription",
		summary: "Grok Build agent and cloud automation plans (cursor.com/pricing).",
		pricingUrl: "https://cursor.com/pricing",
		plans: [
			{
				id: "grok-free",
				name: "Free",
				monthlyUsd: 0,
				billingModel: "per-seat",
				note: "Limited Grok Build agent requests.",
				sourceUrl: "https://cursor.com/pricing",
			},
			{
				id: "grok-plus",
				name: "Plus",
				monthlyUsd: 8,
				billingModel: "per-seat",
				note: "$8/mo; shared AI usage pool for Grok Chat and Grok Build.",
				sourceUrl: "https://cursor.com/pricing",
			},
			{
				id: "grok-premium",
				name: "Premium",
				monthlyUsd: 30,
				billingModel: "per-seat",
				note: "$30/mo; 4x Plus usage plus cloud agents and automations. Third-party models billed separately.",
				sourceUrl: "https://cursor.com/pricing",
			},
			{
				id: "grok-super",
				name: "Super",
				monthlyUsd: 100,
				billingModel: "per-seat",
				note: "$100/mo; 15x Plus usage. Third-party models billed separately.",
				sourceUrl: "https://cursor.com/pricing",
			},
			{
				id: "grok-ultra",
				name: "Ultra",
				monthlyUsd: 200,
				billingModel: "per-seat",
				note: "$200/mo; 50x Plus usage. Third-party models billed separately.",
				sourceUrl: "https://cursor.com/pricing",
			},
		],
	},
	{
		id: "devin",
		name: "Devin",
		category: "agent-subscription",
		summary: "Cognition's Devin Desktop and Devin Cloud plans.",
		pricingUrl: "https://devin.ai/pricing",
		plans: [
			{
				id: "devin-free",
				name: "Free",
				monthlyUsd: 0,
				billingModel: "per-seat",
				note: "Light quota to code with agents.",
				sourceUrl: "https://devin.ai/pricing",
			},
			{
				id: "devin-pro",
				name: "Pro",
				monthlyUsd: 20,
				billingModel: "per-seat",
				note: "$20/mo; full model availability and Devin Cloud access.",
				sourceUrl: "https://devin.ai/pricing",
			},
			{
				id: "devin-max",
				name: "Max",
				monthlyUsd: 200,
				billingModel: "per-seat",
				note: "$200/mo; significantly higher quotas and Devin Bots.",
				sourceUrl: "https://devin.ai/pricing",
			},
			{
				id: "devin-teams",
				name: "Teams",
				monthlyUsd: 80,
				billingModel: "flat-team",
				maxSeats: 100,
				note: "Flat $80/mo for up to 100 members (no per-seat fee); usage draws from shared on-demand credits.",
				sourceUrl: "https://devin.ai/pricing",
			},
		],
	},
	{
		id: "zuse",
		name: "Zuse",
		category: "workspace-cloud",
		summary: "Open-source local and cloud agent workspace. Bring your own agent subscriptions ($0 for AI tokens).",
		pricingUrl: "https://www.zuse.sh/pricing",
		plans: [
			{
				id: "zuse-free",
				name: "Local (Free during beta)",
				monthlyUsd: 0,
				billingModel: "per-seat",
				note: "$0 during beta for agents on your own computer with your own subscriptions.",
				sourceUrl: "https://www.zuse.sh/pricing",
			},
			{
				id: "zuse-cloud",
				name: "Cloud",
				monthlyUsd: 20,
				billingModel: "per-seat",
				note: "$1 first week, then $20/mo; 160 vCPU-hours/mo for cloud computers.",
				sourceUrl: "https://www.zuse.sh/pricing",
			},
			{
				id: "zuse-cloud-max",
				name: "Cloud Max",
				monthlyUsd: 50,
				billingModel: "per-seat",
				note: "$50/mo; 400 vCPU-hours/mo.",
				sourceUrl: "https://www.zuse.sh/pricing",
			},
			{
				id: "zuse-cloud-max-2x",
				name: "Cloud Max 2x",
				monthlyUsd: 100,
				billingModel: "per-seat",
				note: "$100/mo; 800 vCPU-hours/mo.",
				sourceUrl: "https://www.zuse.sh/pricing",
			},
			{
				id: "zuse-cloud-max-4x",
				name: "Cloud Max 4x",
				monthlyUsd: 200,
				billingModel: "per-seat",
				note: "$200/mo; 1,600 vCPU-hours/mo.",
				sourceUrl: "https://www.zuse.sh/pricing",
			},
		],
	},
];

/**
 * Unit suffix shown next to a plan's list price.
 * Zuse's pricing page lists per-plan prices such as "$20/mo" and never says "per seat",
 * so Zuse plans are labelled "/mo" rather than "/seat/mo".
 */
export function planPriceUnitLabel(vendorId: string, plan: AgentPlan, style: "short" | "long" = "long"): string {
	if (plan.billingModel === "flat-team") return style === "short" ? " flat" : "/mo flat";
	if (vendorId === "zuse") return style === "short" ? "" : "/mo";
	return style === "short" ? "/seat" : "/seat/mo";
}

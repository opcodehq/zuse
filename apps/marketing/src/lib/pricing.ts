export interface PricingPlan {
	name: string;
	price: string;
	period: string;
	summary: string;
	features: string[];
	download: boolean;
	offer: {
		/** Numeric recurring or list price in USD, as schema.org expects it. */
		amount: string;
		description: string;
		availability: "InStock" | "LimitedAvailability";
		/** Set for recurring plans; omitted for the free local plan. */
		billedMonthly?: boolean;
	};
}

/** Live prices from www.zuse.sh/pricing and docs.zuse.sh/how-to/cloud-plans-billing, checked 2 December 2026. */
export const PRICING_PLANS: PricingPlan[] = [
	{
		name: "Free",
		price: "$0",
		period: "during beta",
		summary: "Agents on your own computer.",
		features: [
			"Open-source desktop app",
			"Parallel chats and Git worktrees",
			"Bring your own agent keys or subscriptions",
			"Local files, terminal, and diff review",
		],
		download: true,
		offer: {
			amount: "0",
			description:
				"Free during beta. The open-source desktop app runs on your computer with your own agent keys or subscriptions. Available for macOS, Windows, and Linux.",
			availability: "InStock",
		},
	},
	{
		name: "Cloud",
		price: "$20",
		period: "/ month · USD after a $1 first week",
		summary: "Isolated cloud computers billed in machine minutes.",
		features: [
			"$1 for the first week, then $20 per month",
			"8,400 machine minutes in the first week, then 33,600 a month",
			"Standard computers, 4 vCPU / 16 GB",
			"Pay as you go after the allowance, at the same rate",
			"$25 default monthly cap you control",
		],
		download: false,
		offer: {
			amount: "20",
			description:
				"$1 for the first week (8,400 machine minutes), then $20 per month in USD with 33,600 machine minutes (about 140 hours on a Standard computer). Pay as you go after the allowance at the same rate, with a $25 default monthly cap. Machine minutes never cover model tokens.",
			availability: "InStock",
			billedMonthly: true,
		},
	},
	{
		name: "Cloud Max",
		price: "$50",
		period: "/ month · USD",
		summary: "More minutes and Large computers.",
		features: [
			"$50 per month",
			"84,000 machine minutes a month (about 350 hours)",
			"Standard and Large computers, up to 8 vCPU / 32 GB",
			"Pay as you go after the allowance, at the same rate",
			"$25 default monthly cap you control",
		],
		download: false,
		offer: {
			amount: "50",
			description:
				"$50 per month in USD with 84,000 machine minutes (about 350 hours) and Standard or Large computers (up to 8 vCPU / 32 GB). Pay as you go after the allowance at the same rate, with a $25 default monthly cap. Machine minutes never cover model tokens.",
			availability: "InStock",
			billedMonthly: true,
		},
	},
];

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

export const MAX_TIERS = [1, 2, 4].map((multiple) => ({
	name: multiple === 1 ? "Cloud Max" : `Cloud Max ${multiple}x`,
	price: 50 * multiple,
	hours: 400 * multiple,
}));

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
		summary: "Isolated cloud computers billed in vCPU-hours.",
		features: [
			"$1 for the first week, then $20 per month",
			"8 vCPU-hours in the first week, then 160 per month",
			"Standard 4 vCPU / 16 GB or Large 8 vCPU / 32 GB",
			"Pay as you go after the allowance, at the same rate",
			"$25 default monthly cap you control",
			"One-on-one setup call with our team",
		],
		download: false,
		offer: {
			amount: "20",
			description:
				"$1 for the first week (8 vCPU-hours), then $20 per month in USD with 160 vCPU-hours (40 hours on Standard or 20 on Large). Both sizes share one allowance, including during the trial. Extra time costs $0.50 per Standard hour or $1 per Large hour, with a $25 default monthly cap. vCPU-hours never cover model tokens.",
			availability: "InStock",
			billedMonthly: true,
		},
	},
	...MAX_TIERS.map(({ name, price, hours }): PricingPlan => ({
		name,
		price: `$${price}`,
		period: "/ month · USD",
		summary: "More vCPU-hours for parallel work.",
		features: [
			`$${price} per month`,
			`${hours.toLocaleString("en")} vCPU-hours a month (${hours / 4} hours on Standard or ${hours / 8} on Large)`,
			"Standard 4 vCPU / 16 GB or Large 8 vCPU / 32 GB",
			"Pay as you go after the allowance, at the same rate",
			"$25 default monthly cap you control",
			"One-on-one setup call with our team",
		],
		download: false,
		offer: {
			amount: String(price),
			description:
				`$${price} per month in USD with ${hours.toLocaleString("en")} vCPU-hours (${hours / 4} hours on Standard or ${hours / 8} on Large). Both sizes share one allowance. Extra time costs $0.50 per Standard hour or $1 per Large hour, with a $25 default monthly cap. vCPU-hours never cover model tokens.`,
			availability: "InStock",
			billedMonthly: true,
		},
	})),
];

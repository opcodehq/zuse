import type { ChineseLocale } from "@/lib/chinese-locales";
import zhHans from "./pricing.zh-Hans.json";
import zhHant from "./pricing.zh-Hant.json";

export interface PricingPlanCopy {
	name: string;
	audience: string;
	price: string;
	period: string;
	features: string[];
	cta: string;
	note: string;
	featured: boolean;
}

/** Every visible string on /pricing. Numbers must match lib/pricing.ts. */
export interface PricingCopy {
	metaTitle: string;
	metaDescription: string;
	eyebrow: string;
	titleLine: string;
	titleAccent: string;
	description: string;
	plans: PricingPlanCopy[];
	badge: string;
	enterpriseEyebrow: string;
	enterpriseTitle: string;
	enterpriseBody: string;
	enterpriseCta: string;
	costsTitle: string;
	costs: { title: string; body: string }[];
	minuteNote: string;
	planLabel: string;
	columns: string[];
	comparison: string[][];
	breadcrumb: string;
}

export const PRICING_COPY_EN: PricingCopy = {
	metaTitle: "Pricing: local and cloud coding agents",
	metaDescription:
		"Local is free during beta. Cloud is $1 for the first week, then $20/month, or $50/month for Cloud Max. Bring your own agent subscriptions.",
	eyebrow: "Pricing / Bring your own agents",
	titleLine: "Local is free during beta.",
	titleAccent: "Cloud is $1, then $20/mo, or $50 for Cloud Max.",
	description:
		"Machine minutes cover cloud computers only. Bring your own agent subscriptions — Zuse never charges for model tokens.",
	plans: [
		{
			name: "Free",
			audience: "For your own computer",
			price: "$0",
			period: "during beta",
			features: [
				"Agents on your own computer",
				"Your own subscriptions and keys",
				"Parallel chats and worktrees",
				"Local files, terminal, and diff review",
				"Open-source desktop app",
			],
			cta: "Download free",
			note: "macOS, Windows, and Linux",
			featured: false,
		},
		{
			name: "Cloud",
			audience: "For getting started",
			price: "$1",
			period: "first week, then $20/mo",
			features: [
				"8,400 machine minutes in the first week",
				"Then 33,600 machine minutes a month (about 140 hours)",
				"Standard computers, 4 vCPU / 16 GB",
				"Pay as you go after, at the same rate",
				"$25 default monthly cap you control",
			],
			cta: "Start for $1",
			note: "Subscribe in the app after you download",
			featured: true,
		},
		{
			name: "Cloud Max",
			audience: "For heavy, parallel use",
			price: "$50",
			period: "/ month",
			features: [
				"84,000 machine minutes a month (about 350 hours)",
				"Standard and Large computers, up to 8 vCPU / 32 GB",
				"Pay as you go after, at the same rate",
				"$25 default monthly cap you control",
			],
			cta: "Get Cloud Max",
			note: "Subscribe in the app after you download",
			featured: false,
		},
	],
	badge: "$1 first week",
	enterpriseEyebrow: "For teams",
	enterpriseTitle: "Enterprise",
	enterpriseBody:
		"More machine minutes, larger computers, invoicing, and support for your team.",
	enterpriseCta: "Book a call",
	costsTitle: "What you pay for",
	costs: [
		{
			title: "$0 for AI tokens",
			body: "Use your own Claude, ChatGPT, and other subscriptions or API keys. Machine minutes never cover model tokens.",
		},
		{
			title: "0% markup",
			body: "Minutes past your allowance cost the same as included ones: $20 per 33,600.",
		},
		{
			title: "Only awake time counts",
			body: "A computer sleeps after about 10 quiet minutes and wakes when you send a message. Asleep computers use no minutes.",
		},
	],
	minuteNote:
		"One machine minute is one minute of a 1 vCPU / 4 GB computer. A Standard 4 vCPU / 16 GB computer uses 4 per awake minute and a Large 8 vCPU / 32 GB computer uses 8. Cloud prices are in USD, before applicable taxes.",
	planLabel: "Plan",
	columns: ["Free", "Cloud", "Cloud Max", "Enterprise"],
	comparison: [
		["Machine minutes a month", "—", "33,600", "84,000", "More"],
		["First week for $1", "—", "Yes", "—", "—"],
		["Largest computer", "Your own", "4 vCPU / 16 GB", "8 vCPU / 32 GB", "Larger"],
		["Pay as you go", "—", "Yes", "Yes", "Yes"],
		["Invoicing", "—", "—", "—", "Yes"],
	],
	breadcrumb: "Pricing",
};

export const PRICING_COPY: Record<"en" | ChineseLocale, PricingCopy> = {
	en: PRICING_COPY_EN,
	"zh-Hans": zhHans,
	"zh-Hant": zhHant,
};

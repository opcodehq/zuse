import { MINUTES_CALCULATOR_EN, type MinutesCalculatorCopy } from "@/components/demos/MinutesCalculator";
import type { WebsiteLocale } from "@/i18n/registry";
import zhHansJson from "./copy/pricing.zh-Hans.json";
import zhHantJson from "./copy/pricing.zh-Hant.json";

// Full copies, calculator included. Written from PRICING_COPY_EN; numbers must match lib/pricing.ts.
const full = import.meta.glob<{ default: PricingCopy }>("./copy/pricing.{fr,de,ja,ko}.json", { eager: true });
const fullCopy = (locale: string): PricingCopy => {
	const mod = full[`./copy/pricing.${locale}.json`];
	if (!mod) throw new Error(`Missing lib/copy/pricing.${locale}.json`);
	return mod.default;
};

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
	plansLabel: string;
	calculatorTitle: string;
	calculatorBody: string;
	calculator: MinutesCalculatorCopy;
	compareTitle: string;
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
	plansLabel: "Plans",
	calculatorTitle: "How many minutes do you need?",
	calculatorBody: "Move the sliders to match how you work. Only awake time counts.",
	calculator: MINUTES_CALCULATOR_EN,
	compareTitle: "Compare plans",
};

/**
 * The translated pages reuse the previous site's copy files verbatim, so
 * metadata and visible text match what is already indexed. The page sections
 * added since then are translated here.
 */
const PRICING_COPY_ZH_HANS: PricingCopy = {
	...zhHansJson,
	plansLabel: "套餐",
	calculatorTitle: "你需要多少分钟？",
	calculatorBody: "拖动滑块，贴合你的工作方式。只计算唤醒时间。",
	calculator: {
		agents: "同时唤醒的智能体",
		hours: "每个智能体每个工作日的唤醒时长",
		hoursValue: "{v} 小时",
		size: "计算机规格",
		assumption: "按每月 22 个工作日计算。休眠中的计算机不消耗分钟。",
		estimate: "你每月大约会用掉",
		unit: "机器分钟",
		bestFit: "最合适的套餐",
		perMonth: " / 月",
		overage: "包含 {included} 分钟，另有 {over} 分钟按相同费率按量付费。",
		fits: "在套餐包含的 {included} 分钟以内。",
		numberLocale: "zh-CN",
	},
	compareTitle: "套餐对比",
};

const PRICING_COPY_ZH_HANT: PricingCopy = {
	...zhHantJson,
	plansLabel: "方案",
	calculatorTitle: "你需要多少分鐘？",
	calculatorBody: "拖動滑桿，貼合你的工作方式。只計算喚醒時間。",
	calculator: {
		agents: "同時喚醒的代理",
		hours: "每個代理每個工作日的喚醒時數",
		hoursValue: "{v} 小時",
		size: "電腦規格",
		assumption: "以每月 22 個工作日計算。休眠中的電腦不消耗分鐘。",
		estimate: "你每月大約會用掉",
		unit: "機器分鐘",
		bestFit: "最適合的方案",
		perMonth: " / 月",
		overage: "包含 {included} 分鐘，另有 {over} 分鐘按相同費率按量計費。",
		fits: "在方案包含的 {included} 分鐘以內。",
		numberLocale: "zh-TW",
	},
	compareTitle: "方案比較",
};

export const PRICING_COPY: Record<WebsiteLocale, PricingCopy> = {
	en: PRICING_COPY_EN,
	fr: fullCopy("fr"),
	de: fullCopy("de"),
	"zh-Hans": PRICING_COPY_ZH_HANS,
	"zh-Hant": PRICING_COPY_ZH_HANT,
	ja: fullCopy("ja"),
	ko: fullCopy("ko"),
};

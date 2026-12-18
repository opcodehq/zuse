import { MINUTES_CALCULATOR_EN, type MinutesCalculatorCopy } from "@/components/demos/MinutesCalculator";
import type { WebsiteLocale } from "@/i18n/registry";
import { MAX_TIERS } from "./pricing";
import zhHansJson from "./copy/pricing.zh-Hans.json";
import zhHantJson from "./copy/pricing.zh-Hant.json";

// Full copies, calculator included. Written from PRICING_COPY_EN; numbers must match lib/pricing.ts.
const full = import.meta.glob<{ default: PricingCopy }>("./copy/pricing.{fr,de,ja,ko}.json", { eager: true });
const fullCopy = (locale: string): PricingCopy => {
	const mod = full[`./copy/pricing.${locale}.json`];
	if (!mod) throw new Error(`Missing lib/copy/pricing.${locale}.json`);
	return withMaxTiers(mod.default);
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

// Each locale supplies one Max card and comparison column shared by all multiples.
function withMaxTiers(copy: PricingCopy): PricingCopy {
	const [free, cloud, max] = copy.plans;
	const format = (hours: number) => hours.toLocaleString(copy.calculator.numberLocale);
	const cards = MAX_TIERS.map(({ name, hours, price }) => ({
		...max,
		name,
		price: max.price.replace("{price}", String(price)),
		cta: max.cta.replace(max.name, name),
		features: [
			max.features[0]
				.replace("{hours}", format(hours))
				.replace("{standard}", format(hours / 4))
				.replace("{large}", format(hours / 8)),
			...max.features.slice(1),
		],
	}));
	const [localLabel, cloudLabel, , enterpriseLabel] = copy.columns;
	return {
		...copy,
		plans: [free, cloud, ...cards],
		columns: [localLabel, cloudLabel, ...cards.map(({ name }) => name), enterpriseLabel],
		comparison: copy.comparison.map(([label, local, base, shared, enterprise], index) => [
			label, local, base,
			...MAX_TIERS.map(({ hours }) => index === 0 ? format(hours) : shared),
			enterprise,
		]),
	};
}

export const PRICING_COPY_EN = withMaxTiers({
	metaTitle: "Pricing: local and cloud coding agents",
	metaDescription:
		"Local is free during beta. Cloud is $1 for the first week, then $20/month. Cloud Max plans are $50, $100 or $200/month. Bring your own agent subscriptions.",
	eyebrow: "Pricing / Bring your own agents",
	titleLine: "Local is free during beta.",
	titleAccent: "Cloud is $1 for the first week, then $20/month. Cloud Max plans are $50, $100 or $200/month.",
	description:
		"vCPU-hours cover cloud computers only. Bring your own agent subscriptions — Zuse never charges for model tokens.",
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
				"8 vCPU-hours in the first week (2 hours on Standard or 1 on Large)",
				"Then 160 vCPU-hours a month (40 hours on Standard or 20 on Large)",
				"Standard 4 vCPU / 16 GB or Large 8 vCPU / 32 GB",
				"Pay as you go after, at the same rate",
				"$25 default monthly cap you control",
				"One-on-one setup call with our team",
			],
			cta: "Start for $1",
			note: "Subscribe in the app after you download",
			featured: true,
		},
		{
			name: "Cloud Max",
			audience: "For heavy, parallel use",
			price: "${price}",
			period: "/ month",
			features: [
				"{hours} vCPU-hours a month ({standard} hours on Standard or {large} on Large)",
				"Standard 4 vCPU / 16 GB or Large 8 vCPU / 32 GB",
				"Pay as you go after, at the same rate",
				"$25 default monthly cap you control",
				"One-on-one setup call with our team",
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
		"More vCPU-hours, larger computers, invoicing, and support for your team.",
	enterpriseCta: "Book a call",
	costsTitle: "What you pay for",
	costs: [
		{
			title: "$0 for AI tokens",
			body: "Use your own Claude, ChatGPT, and other subscriptions or API keys. vCPU-hours never cover model tokens.",
		},
		{
			title: "0% markup",
			body: "Extra time costs $0.50 per Standard hour or $1 per Large hour, the same rate as included vCPU-hours.",
		},
		{
			title: "Only awake time counts",
			body: "A computer sleeps after about 10 quiet minutes and wakes when you send a message. Asleep computers use no vCPU-hours.",
		},
	],
	minuteNote:
		"Both sizes draw from one allowance, including during the trial. An awake hour uses 4 vCPU-hours on Standard or 8 on Large. Cloud prices are in USD, before applicable taxes.",
	planLabel: "Plan",
	columns: ["Free", "Cloud", "Cloud Max", "Enterprise"],
	comparison: [
		["vCPU-hours a month", "—", "160", "400", "More"],
		["First week for $1", "—", "Yes", "—", "—"],
		["Largest computer", "Your own", "8 vCPU / 32 GB", "8 vCPU / 32 GB", "Larger"],
		["Pay as you go", "—", "Yes", "Yes", "Yes"],
		["One-on-one setup call", "—", "Yes", "Yes", "Yes"],
		["Invoicing", "—", "—", "—", "Yes"],
	],
	breadcrumb: "Pricing",
	plansLabel: "Plans",
	calculatorTitle: "How many vCPU-hours do you need?",
	calculatorBody: "Move the sliders to match how you work. Only awake time counts.",
	calculator: MINUTES_CALCULATOR_EN,
	compareTitle: "Compare plans",
});

/**
 * The translated pages reuse the previous site's copy files verbatim, so
 * metadata and visible text match what is already indexed. The page sections
 * added since then are translated here.
 */
const PRICING_COPY_ZH_HANS: PricingCopy = {
	...zhHansJson,
	plansLabel: "套餐",
	calculatorTitle: "你需要多少 vCPU 小时？",
	calculatorBody: "拖动滑块，贴合你的工作方式。只计算唤醒时间。",
	calculator: {
		agents: "同时唤醒的智能体",
		hours: "每个智能体每个工作日的唤醒时长",
		hoursValue: "{v} 小时",
		size: "计算机规格",
		assumption: "按每月 22 个工作日计算。休眠中的计算机不消耗额度。",
		estimate: "你每月大约会用掉",
		unit: "vCPU 小时",
		bestFit: "最合适的套餐",
		perMonth: " / 月",
		overage: "包含 {included} vCPU 小时，另有 {over} vCPU 小时按相同费率按量付费。",
		fits: "在套餐包含的 {included} vCPU 小时以内。",
		numberLocale: "zh-CN",
	},
	compareTitle: "套餐对比",
};

const PRICING_COPY_ZH_HANT: PricingCopy = {
	...zhHantJson,
	plansLabel: "方案",
	calculatorTitle: "你需要多少 vCPU 小時？",
	calculatorBody: "拖動滑桿，貼合你的工作方式。只計算喚醒時間。",
	calculator: {
		agents: "同時喚醒的代理",
		hours: "每個代理每個工作日的喚醒時數",
		hoursValue: "{v} 小時",
		size: "電腦規格",
		assumption: "以每月 22 個工作日計算。休眠中的電腦不消耗額度。",
		estimate: "你每月大約會用掉",
		unit: "vCPU 小時",
		bestFit: "最適合的方案",
		perMonth: " / 月",
		overage: "包含 {included} vCPU 小時，另有 {over} vCPU 小時按相同費率按量計費。",
		fits: "在方案包含的 {included} vCPU 小時以內。",
		numberLocale: "zh-TW",
	},
	compareTitle: "方案比較",
};

export const PRICING_COPY: Record<WebsiteLocale, PricingCopy> = {
	en: PRICING_COPY_EN,
	fr: fullCopy("fr"),
	de: fullCopy("de"),
	"zh-Hans": withMaxTiers(PRICING_COPY_ZH_HANS),
	"zh-Hant": withMaxTiers(PRICING_COPY_ZH_HANT),
	ja: fullCopy("ja"),
	ko: fullCopy("ko"),
};

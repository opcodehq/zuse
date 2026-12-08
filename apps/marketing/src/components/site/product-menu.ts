import type { WebsiteLocale as SiteLocale } from "@/i18n/registry";

/** The header's Product menu: one entry per product, in every shipped language. */
export type ProductId = "desktop" | "cloud" | "zappers" | "automations" | "plugins" | "mobile";

export const PRODUCT_IDS: ProductId[] = ["desktop", "zappers", "plugins", "automations", "mobile", "cloud"];

export const PRODUCT_LINKS = Object.fromEntries(PRODUCT_IDS.map((id) => [id, `/product/${id}`])) as Record<ProductId, string>;

// Stroke icons for the Product menu, 24-unit grid
export const PRODUCT_ICONS: Record<ProductId, string> = {
	desktop: "M3 5h18v11H3zM8 20h8M12 16v4",
	cloud: "M7 18a5 5 0 0 1-.6-9.96A6 6 0 0 1 18 8a4.5 4.5 0 0 1-.5 10H7Z",
	zappers: "M5 9a5 5 0 0 1 5-5h4a5 5 0 0 1 5 5v6a5 5 0 0 1-5 5h-4a5 5 0 0 1-5-5zM9.5 11v2.5M14.5 11v2.5",
	automations: "M13 2 4 14h7l-1 8 9-12h-7l1-8Z",
	plugins: "M9 2v5M15 2v5M6 7h12v4a6 6 0 0 1-12 0V7ZM12 17v5",
	mobile: "M7 2h10a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2ZM10.5 18.5h3",
};

type MenuCopy = {
	items: Record<ProductId, { title: string; body: string }>;
	featureTitle: string;
	featureBody: string;
	featureCta: string;
	moreLabel: string;
	betaLabel: string;
};

const en: MenuCopy = {
	items: {
		desktop: { title: "Desktop app", body: "Run agents side by side on macOS, Windows and Linux." },
		cloud: { title: "Zuse Cloud", body: "Tag @zuse and get work back from a cloud computer." },
		zappers: { title: "Zappers", body: "Orchestrators that turn one goal into many threads." },
		automations: { title: "Automations", body: "Run agents on a schedule, a webhook or a new issue." },
		plugins: { title: "Plugins & Skills", body: "Connect Slack, Linear and GitHub. Teach agents your playbooks." },
		mobile: { title: "iOS and Android", body: "Follow, approve and merge from your phone." },
	},
	featureTitle: "Zuse Cloud is in beta",
	featureBody: "Every task on its own cloud computer, $1 for the first week.",
	featureCta: "See what's new",
	moreLabel: "Also",
	betaLabel: "Beta",
};

const MENU: Partial<Record<SiteLocale, MenuCopy>> = {
	en,
	fr: {
		items: {
			desktop: { title: "Application de bureau", body: "Vos agents côte à côte sur macOS, Windows et Linux." },
			cloud: { title: "Zuse Cloud", body: "Taguez @zuse et récupérez le travail depuis un ordinateur cloud." },
			zappers: { title: "Zappers", body: "Des orchestrateurs qui transforment un objectif en plusieurs fils." },
			automations: { title: "Automatisations", body: "Des agents lancés par un planning, un webhook ou un ticket." },
			plugins: { title: "Plugins et skills", body: "Slack, Linear, GitHub, Notion, Sentry et plus encore." },
			mobile: { title: "iOS et Android", body: "Suivez, approuvez et fusionnez depuis votre téléphone." },
		},
		featureTitle: "Zuse Cloud est en bêta",
		featureBody: "Chaque tâche sur son propre ordinateur cloud, 1 $ la première semaine.",
		featureCta: "Voir les nouveautés",
		moreLabel: "Aussi",
		betaLabel: "Bêta",
	},
	de: {
		items: {
			desktop: { title: "Desktop-App", body: "Agenten nebeneinander auf macOS, Windows und Linux." },
			cloud: { title: "Zuse Cloud", body: "@zuse markieren und Arbeit von einem Cloud-Computer zurückbekommen." },
			zappers: { title: "Zappers", body: "Orchestratoren, die aus einem Ziel viele Threads machen." },
			automations: { title: "Automatisierungen", body: "Agenten per Zeitplan, Webhook oder neuem Issue starten." },
			plugins: { title: "Plugins & Skills", body: "Slack, Linear, GitHub, Notion, Sentry und mehr." },
			mobile: { title: "iOS und Android", body: "Verfolgen, freigeben und mergen vom Telefon aus." },
		},
		featureTitle: "Zuse Cloud ist in der Beta",
		featureBody: "Jede Aufgabe auf ihrem eigenen Cloud-Computer, 1 $ für die erste Woche.",
		featureCta: "Neuigkeiten ansehen",
		moreLabel: "Außerdem",
		betaLabel: "Beta",
	},
	"zh-Hans": {
		items: {
			desktop: { title: "桌面应用", body: "在 macOS、Windows 和 Linux 上并排运行智能体。" },
			cloud: { title: "Zuse Cloud", body: "@zuse 一下，从云端电脑拿回成果。" },
			zappers: { title: "Zappers", body: "把一个目标拆成多个线程的编排者。" },
			automations: { title: "自动化", body: "按计划、Webhook 或新问题运行智能体。" },
			plugins: { title: "插件与技能", body: "Slack、Linear、GitHub、Notion、Sentry 等。" },
			mobile: { title: "iOS 与 Android", body: "在手机上跟进、批准和合并。" },
		},
		featureTitle: "Zuse Cloud 公测中",
		featureBody: "每个任务都有自己的云端电脑，首周仅需 $1。",
		featureCta: "查看更新",
		moreLabel: "更多",
		betaLabel: "公测",
	},
	"zh-Hant": {
		items: {
			desktop: { title: "桌面應用程式", body: "在 macOS、Windows 與 Linux 上並排執行代理。" },
			cloud: { title: "Zuse Cloud", body: "@zuse 一下，從雲端電腦取回成果。" },
			zappers: { title: "Zappers", body: "把一個目標拆成多個執行緒的協調者。" },
			automations: { title: "自動化", body: "依排程、Webhook 或新議題執行代理。" },
			plugins: { title: "外掛與技能", body: "Slack、Linear、GitHub、Notion、Sentry 等。" },
			mobile: { title: "iOS 與 Android", body: "在手機上追蹤、核准與合併。" },
		},
		featureTitle: "Zuse Cloud 測試中",
		featureBody: "每個任務都有自己的雲端電腦，首週僅需 $1。",
		featureCta: "查看更新",
		moreLabel: "更多",
		betaLabel: "測試",
	},
	ja: {
		items: {
			desktop: { title: "デスクトップアプリ", body: "macOS、Windows、Linux でエージェントを並べて実行。" },
			cloud: { title: "Zuse Cloud", body: "@zuse とタグ付けして、クラウドから成果を受け取る。" },
			zappers: { title: "Zappers", body: "ひとつの目標を多数のスレッドに分けるオーケストレーター。" },
			automations: { title: "オートメーション", body: "スケジュール、Webhook、新しい Issue でエージェントを起動。" },
			plugins: { title: "プラグインとスキル", body: "Slack、Linear、GitHub、Notion、Sentry など。" },
			mobile: { title: "iOS と Android", body: "スマートフォンで確認、承認、マージ。" },
		},
		featureTitle: "Zuse Cloud はベータ版です",
		featureBody: "タスクごとに専用のクラウドコンピューター。最初の1週間は $1。",
		featureCta: "最新情報を見る",
		moreLabel: "その他",
		betaLabel: "ベータ",
	},
	ko: {
		items: {
			desktop: { title: "데스크톱 앱", body: "macOS, Windows, Linux에서 에이전트를 나란히 실행." },
			cloud: { title: "Zuse Cloud", body: "@zuse를 태그하고 클라우드 컴퓨터에서 결과를 받으세요." },
			zappers: { title: "Zappers", body: "하나의 목표를 여러 스레드로 나누는 오케스트레이터." },
			automations: { title: "자동화", body: "일정, 웹훅, 새 이슈로 에이전트 실행." },
			plugins: { title: "플러그인 & 스킬", body: "Slack, Linear, GitHub, Notion, Sentry 등." },
			mobile: { title: "iOS와 Android", body: "휴대폰에서 확인하고 승인하고 병합하세요." },
		},
		featureTitle: "Zuse Cloud 베타",
		featureBody: "모든 작업에 전용 클라우드 컴퓨터, 첫 주 $1.",
		featureCta: "새 소식 보기",
		moreLabel: "더 보기",
		betaLabel: "베타",
	},
};

export function productMenu(locale: SiteLocale): MenuCopy {
	return MENU[locale] ?? en;
}

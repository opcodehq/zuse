import type { WebsiteLocale } from "@/i18n/registry";
import type { Category, FeatureKey } from "@/lib/cloud-agents";
import de from "@/lib/copy/table.de.json";
import fr from "@/lib/copy/table.fr.json";
import ja from "@/lib/copy/table.ja.json";
import ko from "@/lib/copy/table.ko.json";

export type TableLocale = WebsiteLocale;

/** Interface strings for the agents table. Row data stays in English. */
export interface TableCopy {
	all: string;
	categories: Record<Category, string>;
	features: Record<FeatureKey, { short: string; long: string; filter: string }>;
	web: string;
	sort: {
		default: string;
		reputation: string;
		name: string;
		agents: string;
		since: string;
	};
	yes: string;
	no: string;
	notVerified: string;
	openSourceFilter: string;
	freeCloudTier: string;
	handTitle: string;
	hand: string;
	anyAcpSuffix: string;
	anyAcp: string;
	details: string;
	integrations: string;
	githubStars: string;
	hnStories: string;
	lastPush: string;
	sinceNote: string;
	sources: string;
	searchLabel: string;
	searchPlaceholder: string;
	sortLabel: string;
	column: string;
	hideStale: string;
	/** "{shown}" and "{total}" are replaced. */
	showing: string;
	categoriesAria: string;
	tableAria: string;
	headers: {
		product: string;
		category: string;
		agents: string;
		agentsTitle: string;
		license: string;
		licenseTitle: string;
		price: string;
		freeCloud: string;
		freeCloudTitle: string;
		reputation: string;
		reputationTitle: string;
		since: string;
		notes: string;
	};
	/** Sentence end after a list, e.g. "." */
	period: string;
	featuresGroup: string;
	platformsGroup: string;
	resetAll: string;
	clearSearch: string;
	emptyTitle: string;
	emptyBody: string;
	stats: { tools: string; hand: string; categories: string; checked: string };
}

const EN: TableCopy = {
	all: "All",
	categories: {
		"Cloud agent": "Cloud agent",
		"Agent workspace": "Agent workspace",
		"Terminal agent": "Terminal agent",
		"IDE agent": "IDE agent",
		"App builder": "App builder",
		"Code review": "Code review",
		"Task runner": "Task runner",
		"Multi-agent swarm": "Multi-agent swarm",
	},
	features: {
		cloud: { short: "Cloud", long: "Hosted cloud agents", filter: "Hosted cloud agents" },
		remote: {
			short: "Remote",
			long: "Runs on your own remote machine, over SSH or self-hosted",
			filter: "Runs on your own remote machine",
		},
		orchestration: {
			short: "Parallel",
			long: "Multi-agent or parallel agents",
			filter: "Multi-agent or parallel agents",
		},
		byo: {
			short: "BYO",
			long: "Bring your own subscription or API key",
			filter: "Bring your own subscription or API key",
		},
		mcp: {
			short: "MCP",
			long: "Model Context Protocol support",
			filter: "Model Context Protocol support",
		},
		plugins: { short: "Plugins", long: "Plugins or extensions", filter: "Plugins or extensions" },
	},
	web: "Web",
	sort: {
		default: "Category",
		reputation: "Reputation",
		name: "Name",
		agents: "Agents supported",
		since: "Newest",
	},
	yes: "Yes",
	no: "No",
	notVerified: "not verified",
	openSourceFilter: "Open source",
	freeCloudTier: "Free cloud tier",
	handTitle: "Pricing and features from the product's own site",
	hand: "From the vendor",
	anyAcpSuffix: ", any ACP agent",
	anyAcp: "Any ACP agent",
	details: "Details",
	integrations: "Integrations named:",
	githubStars: "GitHub stars",
	hnStories: "Hacker News stories",
	lastPush: "Last push",
	sinceNote: "Since:",
	sources: "Sources:",
	searchLabel: "Search products",
	searchPlaceholder: "Search name, agent or description",
	sortLabel: "Sort",
	column: "Column",
	hideStale: "Hide archived, inactive and shut down",
	showing: "Showing {shown} of {total}",
	categoriesAria: "Categories",
	tableAria: "Comparison table, scrolls sideways",
	headers: {
		product: "Product",
		category: "Category",
		agents: "Agents",
		agentsTitle: "Agents or harnesses the product names in its docs",
		license: "Open source",
		licenseTitle: "Open source license",
		price: "Price",
		freeCloud: "Free cloud",
		freeCloudTitle: "Can you run hosted cloud agents for $0?",
		reputation: "Reputation",
		reputationTitle: "0–100, see method below",
		since: "Since",
		notes: "Notes",
	},
	period: ".",
	featuresGroup: "Features",
	platformsGroup: "Platforms",
	resetAll: "Reset all",
	clearSearch: "Clear search",
	emptyTitle: "No products match",
	emptyBody: "Try fewer filters or a shorter search.",
	stats: {
		tools: "Tools compared",
		hand: "From the vendor",
		categories: "Categories",
		checked: "Updated",
	},
};

const ZH_HANS: TableCopy = {
	all: "全部",
	categories: {
		"Cloud agent": "云端智能体",
		"Agent workspace": "智能体工作区",
		"Terminal agent": "终端智能体",
		"IDE agent": "IDE 智能体",
		"App builder": "应用构建器",
		"Code review": "代码审查",
		"Task runner": "任务运行器",
		"Multi-agent swarm": "多智能体集群",
	},
	features: {
		cloud: { short: "云端", long: "托管的云端智能体", filter: "托管的云端智能体" },
		remote: {
			short: "远程",
			long: "在你自己的远程机器上运行，通过 SSH 或自托管",
			filter: "在你自己的远程机器上运行",
		},
		orchestration: {
			short: "并行",
			long: "多智能体或并行智能体",
			filter: "多智能体或并行智能体",
		},
		byo: {
			short: "自带",
			long: "使用你自己的订阅或 API 密钥",
			filter: "使用你自己的订阅或 API 密钥",
		},
		mcp: { short: "MCP", long: "支持 Model Context Protocol", filter: "支持 MCP" },
		plugins: { short: "插件", long: "插件或扩展", filter: "插件或扩展" },
	},
	web: "网页",
	sort: {
		default: "类别",
		reputation: "热度",
		name: "名称",
		agents: "支持的智能体数",
		since: "最新",
	},
	yes: "是",
	no: "否",
	notVerified: "未核实",
	openSourceFilter: "开源",
	freeCloudTier: "免费云端套餐",
	handTitle: "价格和功能来自产品自己的网站",
	hand: "来自官网",
	anyAcpSuffix: "，以及任何 ACP 智能体",
	anyAcp: "任何 ACP 智能体",
	details: "详情",
	integrations: "提到的集成：",
	githubStars: "GitHub 星标",
	hnStories: "Hacker News 帖子",
	lastPush: "最近推送",
	sinceNote: "起始：",
	sources: "来源：",
	searchLabel: "搜索产品",
	searchPlaceholder: "搜索名称、智能体或描述（英文）",
	sortLabel: "排序",
	column: "列",
	hideStale: "隐藏已归档、不活跃和已关闭的产品",
	showing: "显示 {shown} / {total} 个",
	categoriesAria: "类别",
	tableAria: "对比表，可横向滚动",
	headers: {
		product: "产品",
		category: "类别",
		agents: "智能体",
		agentsTitle: "产品文档中列出的智能体或框架",
		license: "开源",
		licenseTitle: "开源许可证",
		price: "价格",
		freeCloud: "免费云端",
		freeCloudTitle: "能否免费运行托管的云端智能体？",
		reputation: "热度",
		reputationTitle: "0–100，计算方法见下文",
		since: "起始",
		notes: "备注",
	},
	period: "。",
	featuresGroup: "功能",
	platformsGroup: "平台",
	resetAll: "全部重置",
	clearSearch: "清除搜索",
	emptyTitle: "没有匹配的产品",
	emptyBody: "试试减少筛选条件或缩短搜索词。",
	stats: {
		tools: "收录工具",
		hand: "来自官网",
		categories: "类别",
		checked: "最近更新",
	},
};

const ZH_HANT: TableCopy = {
	all: "全部",
	categories: {
		"Cloud agent": "雲端代理",
		"Agent workspace": "代理工作區",
		"Terminal agent": "終端代理",
		"IDE agent": "IDE 代理",
		"App builder": "應用程式建構工具",
		"Code review": "程式碼審查",
		"Task runner": "任務執行器",
		"Multi-agent swarm": "多代理叢集",
	},
	features: {
		cloud: { short: "雲端", long: "託管的雲端代理", filter: "託管的雲端代理" },
		remote: {
			short: "遠端",
			long: "在你自己的遠端機器上執行，透過 SSH 或自行託管",
			filter: "在你自己的遠端機器上執行",
		},
		orchestration: {
			short: "並行",
			long: "多代理或並行代理",
			filter: "多代理或並行代理",
		},
		byo: {
			short: "自備",
			long: "使用你自己的訂閱或 API 金鑰",
			filter: "使用你自己的訂閱或 API 金鑰",
		},
		mcp: { short: "MCP", long: "支援 Model Context Protocol", filter: "支援 MCP" },
		plugins: { short: "外掛", long: "外掛或擴充功能", filter: "外掛或擴充功能" },
	},
	web: "網頁",
	sort: {
		default: "類別",
		reputation: "熱度",
		name: "名稱",
		agents: "支援的代理數",
		since: "最新",
	},
	yes: "是",
	no: "否",
	notVerified: "未查證",
	openSourceFilter: "開源",
	freeCloudTier: "免費雲端方案",
	handTitle: "價格和功能來自產品自己的網站",
	hand: "來自官網",
	anyAcpSuffix: "，以及任何 ACP 代理",
	anyAcp: "任何 ACP 代理",
	details: "詳細資訊",
	integrations: "提到的整合：",
	githubStars: "GitHub 星號",
	hnStories: "Hacker News 文章",
	lastPush: "最近推送",
	sinceNote: "起始：",
	sources: "來源：",
	searchLabel: "搜尋產品",
	searchPlaceholder: "搜尋名稱、代理或說明（英文）",
	sortLabel: "排序",
	column: "欄位",
	hideStale: "隱藏已封存、不活躍和已關閉的產品",
	showing: "顯示 {shown} / {total} 個",
	categoriesAria: "類別",
	tableAria: "比較表，可橫向捲動",
	headers: {
		product: "產品",
		category: "類別",
		agents: "代理",
		agentsTitle: "產品文件中列出的代理或框架",
		license: "開源",
		licenseTitle: "開源授權",
		price: "價格",
		freeCloud: "免費雲端",
		freeCloudTitle: "能否免費執行託管的雲端代理？",
		reputation: "熱度",
		reputationTitle: "0–100，計算方式見下文",
		since: "起始",
		notes: "備註",
	},
	period: "。",
	featuresGroup: "功能",
	platformsGroup: "平台",
	resetAll: "全部重設",
	clearSearch: "清除搜尋",
	emptyTitle: "沒有符合的產品",
	emptyBody: "試試減少篩選條件或縮短搜尋詞。",
	stats: {
		tools: "收錄工具",
		hand: "來自官網",
		categories: "類別",
		checked: "最近更新",
	},
};

export const TABLE_COPY: Record<TableLocale, TableCopy> = {
	en: EN,
	fr,
	de,
	"zh-Hans": ZH_HANS,
	"zh-Hant": ZH_HANT,
	ja,
	ko,
};

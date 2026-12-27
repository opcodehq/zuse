import { isWebsiteLocale, type WebsiteLocale } from "@/i18n/registry";

/** Header, footer and language UI strings. English matches the original design. */
export interface SiteCopy {
	nav: {
		product: string;
		useCases: string;
		resources: string;
		pricing: string;
		docs: string;
		blog: string;
		changelog: string;
		menu: string;
	};
	mainNav: string;
	language: string;
	/** `{n}` is the star count. */
	githubStars: string;
	github: string;
	download: string;
	tagline: string;
	columns: { product: string; resources: string; community: string; legal: string; trust: string };
	links: {
		download: string;
		pricing: string;
		changelog: string;
		releases: string;
		docs: string;
		blog: string;
		compare: string;
		privacy: string;
		terms: string;
		security: string;
		cookies: string;
		acceptableUse: string;
		dataRights: string;
		subprocessors: string;
		accessibility: string;
		developers: string;
		dither: string;
		tools: string;
		guidedReview: string;
	};
	copyright: string;
	/** Shown in the suggested language; `{language}` is its name. */
	suggestion: string;
	dismissSuggestion: string;
}

export const SITE_COPY: Record<WebsiteLocale, SiteCopy> = {
	en: {
		nav: { product: "Product", useCases: "Use cases", resources: "Resources", menu: "Menu", pricing: "Pricing", docs: "Docs", blog: "Blog", changelog: "Changelog" },
		mainNav: "Main",
		language: "Language",
		githubStars: "Star Zuse on GitHub ({n} stars)",
		github: "Zuse on GitHub",
		download: "Download",
		tagline: "Open source AI interns for your engineering team.",
		columns: { product: "Product", resources: "Resources", community: "Community", legal: "Legal", trust: "Trust" },
		links: {
			download: "Download",
			pricing: "Pricing",
			changelog: "Changelog",
			releases: "Releases",
			docs: "Docs",
			blog: "Blog",
			compare: "Compare agents",
			privacy: "Privacy",
			terms: "Terms",
			security: "Security",
			cookies: "Cookie Policy",
			acceptableUse: "Acceptable Use",
			dataRights: "Data Rights",
			subprocessors: "Subprocessors",
			accessibility: "Accessibility",
			developers: "Developers",
			dither: "Dither studio",
			tools: "Tools",
			guidedReview: "Guided review demo",
		},
		copyright: "© 2026 Zuse. Open source under AGPL-3.0.",
		suggestion: "Zuse is also available in {language}.",
		dismissSuggestion: "Dismiss language suggestion",
	},
	fr: {
		nav: { product: "Produit", useCases: "Cas d'usage", resources: "Ressources", menu: "Menu", pricing: "Tarifs", docs: "Docs", blog: "Blog", changelog: "Nouveautés" },
		mainNav: "Navigation principale",
		language: "Langue",
		githubStars: "Mettre une étoile à Zuse sur GitHub ({n} étoiles)",
		github: "Zuse sur GitHub",
		download: "Télécharger",
		tagline: "Des Interns IA open source pour votre équipe d'ingénierie.",
		columns: { product: "Produit", resources: "Ressources", community: "Communauté", legal: "Mentions légales", trust: "Confiance" },
		links: {
			download: "Télécharger",
			pricing: "Tarifs",
			changelog: "Nouveautés",
			releases: "Versions",
			docs: "Documentation",
			blog: "Blog",
			compare: "Comparer les agents",
			privacy: "Confidentialité",
			terms: "Conditions",
			security: "Sécurité",
			cookies: "Politique en matière de cookies",
			acceptableUse: "Utilisation acceptable",
			dataRights: "Droits sur les données",
			subprocessors: "Sous-traitants",
			accessibility: "Accessibilité",
			developers: "Développeurs",
			dither: "Studio de tramage",
			tools: "Outils",
			guidedReview: "Démo de revue guidée",
		},
		copyright: "© 2026 Zuse. Open source sous licence AGPL-3.0.",
		suggestion: "Zuse est aussi disponible en {language}.",
		dismissSuggestion: "Ignorer la suggestion de langue",
	},
	de: {
		nav: { product: "Produkt", useCases: "Anwendungsfälle", resources: "Ressourcen", menu: "Menü", pricing: "Preise", docs: "Docs", blog: "Blog", changelog: "Changelog" },
		mainNav: "Hauptnavigation",
		language: "Sprache",
		githubStars: "Zuse auf GitHub einen Stern geben ({n} Sterne)",
		github: "Zuse auf GitHub",
		download: "Download",
		tagline: "Open-Source-KI-Interns für Ihr Engineering-Team.",
		columns: { product: "Produkt", resources: "Ressourcen", community: "Community", legal: "Rechtliches", trust: "Vertrauen" },
		links: {
			download: "Download",
			pricing: "Preise",
			changelog: "Changelog",
			releases: "Releases",
			docs: "Dokumentation",
			blog: "Blog",
			compare: "Agenten vergleichen",
			privacy: "Datenschutz",
			terms: "Nutzungsbedingungen",
			security: "Sicherheit",
			cookies: "Cookie-Richtlinie",
			acceptableUse: "Akzeptable Verwendung",
			dataRights: "Datenrechte",
			subprocessors: "Unterauftragsverarbeiter",
			accessibility: "Zugänglichkeit",
			developers: "Entwickler",
			dither: "Dithering-Studio",
			tools: "Tools",
			guidedReview: "Demo: geführtes Review",
		},
		copyright: "© 2026 Zuse. Open Source unter AGPL-3.0.",
		suggestion: "Zuse gibt es auch auf {language}.",
		dismissSuggestion: "Sprachvorschlag schließen",
	},
	"zh-Hans": {
		nav: { product: "产品", useCases: "使用场景", resources: "资源", menu: "菜单", pricing: "定价", docs: "文档", blog: "博客", changelog: "更新日志" },
		mainNav: "主导航",
		language: "语言",
		githubStars: "在 GitHub 上为 Zuse 加星（{n} 颗星）",
		github: "GitHub 上的 Zuse",
		download: "下载",
		tagline: "为你的工程团队打造的开源 AI Intern。",
		columns: { product: "产品", resources: "资源", community: "社区", legal: "法律信息", trust: "信任中心" },
		links: {
			download: "下载",
			pricing: "定价",
			changelog: "更新日志",
			releases: "版本发布",
			docs: "文档",
			blog: "博客",
			compare: "对比智能体",
			privacy: "隐私政策",
			terms: "服务条款",
			security: "安全",
			cookies: "Cookie 政策",
			acceptableUse: "可接受使用政策",
			dataRights: "数据权利",
			subprocessors: "第三方数据处理方",
			accessibility: "无障碍",
			developers: "开发者",
			dither: "Dither 抖动工作室",
			tools: "工具",
			guidedReview: "引导式审查演示",
		},
		copyright: "© 2026 Zuse。基于 AGPL-3.0 开源。",
		suggestion: "Zuse 也提供{language}版本。",
		dismissSuggestion: "关闭语言建议",
	},
	"zh-Hant": {
		nav: { product: "產品", useCases: "使用情境", resources: "資源", menu: "選單", pricing: "定價", docs: "文件", blog: "部落格", changelog: "更新日誌" },
		mainNav: "主導覽",
		language: "語言",
		githubStars: "在 GitHub 上為 Zuse 加星（{n} 顆星）",
		github: "GitHub 上的 Zuse",
		download: "下載",
		tagline: "為你的工程團隊打造的開源 AI Intern。",
		columns: { product: "產品", resources: "資源", community: "社群", legal: "法律資訊", trust: "信任中心" },
		links: {
			download: "下載",
			pricing: "定價",
			changelog: "更新日誌",
			releases: "版本發佈",
			docs: "文件",
			blog: "部落格",
			compare: "比較代理",
			privacy: "隱私權政策",
			terms: "服務條款",
			security: "安全性",
			cookies: "Cookie 政策",
			acceptableUse: "可接受使用政策",
			dataRights: "資料權利",
			subprocessors: "第三方資料處理方",
			accessibility: "無障礙",
			developers: "開發者",
			dither: "Dither 抖動工作室",
			tools: "工具",
			guidedReview: "引導式審查示範",
		},
		copyright: "© 2026 Zuse。以 AGPL-3.0 授權開源。",
		suggestion: "Zuse 也提供{language}版本。",
		dismissSuggestion: "關閉語言建議",
	},
	ja: {
		nav: { product: "製品", useCases: "ユースケース", resources: "リソース", menu: "メニュー", pricing: "料金", docs: "ドキュメント", blog: "ブログ", changelog: "変更履歴" },
		mainNav: "メインナビゲーション",
		language: "言語",
		githubStars: "GitHub で Zuse にスターする（{n} スター）",
		github: "GitHub の Zuse",
		download: "ダウンロード",
		tagline: "エンジニアリングチームのためのオープンソースの AI Intern。",
		columns: { product: "製品", resources: "リソース", community: "コミュニティ", legal: "法的情報", trust: "信頼" },
		links: {
			download: "ダウンロード",
			pricing: "料金",
			changelog: "変更履歴",
			releases: "リリース",
			docs: "ドキュメント",
			blog: "ブログ",
			compare: "エージェント比較",
			privacy: "プライバシー",
			terms: "利用規約",
			security: "セキュリティ",
			cookies: "クッキーポリシー",
			acceptableUse: "許容される使用方法",
			dataRights: "データの権利",
			subprocessors: "副処理者",
			accessibility: "アクセシビリティ",
			developers: "開発者",
			dither: "ディザースタジオ",
			tools: "ツール",
			guidedReview: "ガイド付きレビューのデモ",
		},
		copyright: "© 2026 Zuse. AGPL-3.0 のオープンソースです。",
		suggestion: "Zuse は{language}でもご利用いただけます。",
		dismissSuggestion: "言語の提案を閉じる",
	},
	ko: {
		nav: { product: "제품", useCases: "활용 사례", resources: "리소스", menu: "메뉴", pricing: "요금", docs: "문서", blog: "블로그", changelog: "변경 내역" },
		mainNav: "기본 메뉴",
		language: "언어",
		githubStars: "GitHub에서 Zuse에 스타 주기 (스타 {n}개)",
		github: "GitHub의 Zuse",
		download: "다운로드",
		tagline: "엔지니어링 팀을 위한 오픈 소스 AI Intern.",
		columns: { product: "제품", resources: "리소스", community: "커뮤니티", legal: "법률", trust: "신뢰" },
		links: {
			download: "다운로드",
			pricing: "요금",
			changelog: "변경 내역",
			releases: "릴리스",
			docs: "문서",
			blog: "블로그",
			compare: "에이전트 비교",
			privacy: "개인정보 처리방침",
			terms: "이용약관",
			security: "보안",
			cookies: "쿠키 정책",
			acceptableUse: "허용되는 사용",
			dataRights: "데이터 권리",
			subprocessors: "하위 프로세서",
			accessibility: "접근성",
			developers: "개발자",
			dither: "디더링 스튜디오",
			tools: "도구",
			guidedReview: "가이드 리뷰 데모",
		},
		copyright: "© 2026 Zuse. AGPL-3.0 오픈 소스.",
		suggestion: "Zuse는 {language}로도 이용할 수 있습니다.",
		dismissSuggestion: "언어 제안 닫기",
	},
};

/** Short labels for the header's language button. */
export const SHORT_LANGUAGE_NAMES: Record<WebsiteLocale, string> = {
	en: "EN",
	fr: "FR",
	de: "DE",
	"zh-Hans": "简中",
	"zh-Hant": "繁中",
	ja: "JA",
	ko: "KO",
};

/** Base passes the page's `lang`; anything unexpected falls back to English. */
export const siteLocale = (value: string | undefined): WebsiteLocale =>
	value && isWebsiteLocale(value) ? value : "en";

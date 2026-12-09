import type { CollectionEntry } from "astro:content";

type BlogMetadata = CollectionEntry<"blog">["data"];

export type BlogCopyLocale = "en" | "zh-Hans" | "zh-Hant";

/** Interface strings around a Journal post. English is the source. */
export const BLOG_COPY = {
	en: {
		journal: "Journal",
		onThisPage: "On this page",
		articleContents: "Article contents",
		faq: "FAQ",
		ctaEyebrow: "Put it into practice",
		ctaTitle: "Your next idea, in motion.",
		keepReading: "Keep reading",
		allStories: "All stories",
		dateLocale: "en-US",
		updated: "Updated",
		categories: { Guide: "Guide", Note: "Note", News: "News" },
		translatedFrom: "",
		originalLink: "",
	},
	"zh-Hans": {
		journal: "产品动态",
		onThisPage: "本页目录",
		articleContents: "文章目录",
		faq: "常见问题",
		ctaEyebrow: "动手试试",
		ctaTitle: "让下一个想法动起来。",
		keepReading: "继续阅读",
		allStories: "全部文章（英文）",
		dateLocale: "zh-CN",
		updated: "更新于",
		categories: { Guide: "指南", Note: "笔记", News: "新闻" },
		translatedFrom:
			"本文译自英文原文。如有出入，价格和产品信息以英文原文和定价页面为准。",
		originalLink: "阅读英文原文",
	},
	"zh-Hant": {
		journal: "產品動態",
		onThisPage: "本頁目錄",
		articleContents: "文章目錄",
		faq: "常見問題",
		ctaEyebrow: "動手試試",
		ctaTitle: "讓下一個想法動起來。",
		keepReading: "繼續閱讀",
		allStories: "全部文章（英文）",
		dateLocale: "zh-TW",
		updated: "更新於",
		categories: { Guide: "指南", Note: "筆記", News: "新聞" },
		translatedFrom:
			"本文譯自英文原文。如有出入，價格與產品資訊以英文原文和定價頁面為準。",
		originalLink: "閱讀英文原文",
	},
} as const satisfies Record<
	BlogCopyLocale,
	{
		categories: Record<BlogMetadata["category"], string>;
		[key: string]: unknown;
	}
>;

export const blogCopy = (locale: BlogCopyLocale = "en") => BLOG_COPY[locale];

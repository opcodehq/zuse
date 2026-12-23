import {
	isWebsiteLocale,
	type WebsiteLocale,
	websiteLocales,
	websitePath,
} from "@/i18n/registry";
import { CHINESE_LOCALES } from "./chinese-locales";
import { ALL_PAGE_PATHS } from "./pages";

/** Every website locale except English, which lives at the unprefixed paths. */
export const TRANSLATED_LOCALES = websiteLocales.filter((locale) => locale !== "en");

/** Journal posts translated into Chinese (content/blog-zh-Hans, content/blog-zh-Hant). */
export const CHINESE_BLOG_SLUGS = [
	"t3-code-alternative",
	"devin-alternatives",
	"conductor-alternative",
	"switch-coding-agents-mid-task",
	"best-claude-code-gui",
	"capy-alternative",
	"open-source-cloud-agents",
	"opencode-vs-zuse",
	"best-cloud-coding-agents",
	"git-worktrees-for-every-chat",
	"run-multiple-claude-code-agents-in-parallel",
	"open-source-coding-agent-orchestrators",
] as const;

/**
 * English paths that also have a translated version, and the locales that
 * have one. "/" exists in every website locale. Add a path here only when its
 * translated page actually ships, so hreflang, the sitemap and in-page links
 * never point at a page that does not exist.
 */
const LOCALIZED_PAGES: Readonly<Record<string, readonly WebsiteLocale[]>> = {
	"/": websiteLocales,
	"/pricing": TRANSLATED_LOCALES,
	"/cloud-coding-agents": TRANSLATED_LOCALES,
	"/developers": TRANSLATED_LOCALES,
	...Object.fromEntries(ALL_PAGE_PATHS.map((path) => [path, TRANSLATED_LOCALES])),
	...Object.fromEntries(
		CHINESE_BLOG_SLUGS.map((slug) => [`/blog/${slug}`, CHINESE_LOCALES]),
	),
};

const normalize = (path: string) =>
	path.length > 1 && path.endsWith("/") ? path.slice(0, -1) : path;

/** Locales with a version of the English `path`, English first. */
export function localesFor(path: string): readonly WebsiteLocale[] {
	const locales = LOCALIZED_PAGES[normalize(path)];
	return locales ? ["en", ...locales.filter((l) => l !== "en")] : ["en"];
}

export function localizedPages(): readonly string[] {
	return Object.keys(LOCALIZED_PAGES);
}

export function hasLocalizedPage(path: string, locale: WebsiteLocale) {
	return localesFor(path).includes(locale);
}

/** `/pricing` + `zh-Hans` -> `/zh-Hans/pricing`; English paths stay as they are. */
export function localizedPath(path: string, locale: WebsiteLocale): string {
	const clean = normalize(path);
	if (locale === "en") return clean;
	return clean === "/" ? `/${locale}` : `/${locale}${clean}`;
}

/**
 * Destination for the language switcher on `path`: the same page in `locale`
 * when a translation ships, otherwise that locale's homepage so switching
 * languages on English-only pages (such as `/blog` or `/changelog`) still works.
 */
export function languageSwitchHref(path: string, locale: WebsiteLocale): string {
	const clean = normalize(path);
	return hasLocalizedPage(clean, locale)
		? localizedPath(clean, locale)
		: websitePath(locale);
}

/**
 * The link to use for an English `path` from a page in `locale`: the translated
 * page when it exists, otherwise the English page. Hashes and query strings are
 * kept.
 */
export function localizedHref(href: string, locale: WebsiteLocale): string {
	if (!href.startsWith("/") || href.startsWith("//")) return href;
	const match = /^([^?#]*)(.*)$/.exec(href);
	const path = match?.[1] || "/";
	const rest = match?.[2] ?? "";
	return hasLocalizedPage(path, locale)
		? localizedPath(path, locale) + rest
		: href;
}

/** `/zh-Hans/pricing.html` or `/fr/index.html` (static build URLs) -> `/zh-Hans/pricing`, `/fr`. */
export const cleanPathname = (pathname: string) => pathname.replace(/(?:\/index)?\.html$/, "") || "/";

/** Splits `/zh-Hans/pricing` into `{ locale: "zh-Hans", path: "/pricing" }`. */
export function splitLocalizedPath(pathname: string): {
	locale: WebsiteLocale;
	path: string;
} {
	const [, first = "", ...rest] = normalize(pathname).split("/");
	if (isWebsiteLocale(first) && first !== "en")
		return { locale: first, path: rest.length ? `/${rest.join("/")}` : "/" };
	return { locale: "en", path: normalize(pathname) || "/" };
}

/**
 * hreflang map for an English `path`: every shipped locale plus an English
 * x-default. `origin` is the site origin (`siteConfig.url`); it is a parameter
 * so this module does not import `seo.ts`, which uses it.
 */
export function languageAlternates(
	path: string,
	origin: string,
): Record<string, string> {
	const absolute = (value: string) => new URL(value, origin).toString();
	return Object.fromEntries([
		...localesFor(path).map((locale) => [
			locale,
			absolute(localizedPath(path, locale)),
		]),
		["x-default", absolute(normalize(path))],
	]);
}

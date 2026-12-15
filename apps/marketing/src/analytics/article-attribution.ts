/**
 * Remembers which blog articles a visitor read, so download clicks made later
 * (on the homepage, the header, or another page) still say which article led
 * there. The values live in the existing first-party PostHog cookie as super
 * properties; no new cookie or storage is added.
 */

export const FIRST_ARTICLE_KEY = "first_blog_article";
export const LAST_ARTICLE_KEY = "last_blog_article";
export const ARTICLES_SEEN_KEY = "blog_articles_seen";

const MAX_ARTICLES_SEEN = 10;
const SLUG = /^[a-z0-9][a-z0-9-]{0,120}$/;
// Optional locale prefix such as /zh-Hans or /zh-Hant.
const ARTICLE_PATH = /^(?:\/[a-z]{2}(?:-[A-Za-z]+)?)?\/blog\/([^/]+)\/?$/;

/** The blog post slug for an article path, or null for any other page. */
export function blogArticleSlug(pathname: string): string | null {
	const match = ARTICLE_PATH.exec(pathname.split(/[?#]/)[0] ?? "");
	const slug = match?.[1]?.toLowerCase();
	return slug && SLUG.test(slug) ? slug : null;
}

function validSlug(value: unknown): string | null {
	return typeof value === "string" && SLUG.test(value) ? value : null;
}

function seenList(value: unknown): string[] {
	const items = Array.isArray(value)
		? value
		: typeof value === "string"
			? value.split(",")
			: [];
	return items.flatMap((item) => {
		const slug = validSlug(typeof item === "string" ? item.trim() : item);
		return slug ? [slug] : [];
	});
}

export type ArticleAttribution = {
	source_article?: string;
	first_blog_article?: string;
	blog_articles_seen?: string;
};

/** Attribution properties derived from stored super properties. */
export function articleAttribution(
	stored: Record<string, unknown> | null | undefined,
): ArticleAttribution {
	if (!stored) return {};
	const last = validSlug(stored[LAST_ARTICLE_KEY]);
	const first = validSlug(stored[FIRST_ARTICLE_KEY]);
	const seen = seenList(stored[ARTICLES_SEEN_KEY]);
	return {
		...(last ? { source_article: last } : {}),
		...(first ? { first_blog_article: first } : {}),
		...(seen.length ? { blog_articles_seen: seen.join(",") } : {}),
	};
}

/** Parses the PostHog persistence cookie (`ph_<key>_posthog`). */
export function readPostHogCookie(
	cookieHeader: string,
	key: string,
): Record<string, unknown> | null {
	for (const part of cookieHeader.split(";")) {
		const trimmed = part.trim();
		const eq = trimmed.indexOf("=");
		if (eq < 0) continue;
		const name = trimmed.slice(0, eq);
		if (name !== `ph_${key}_posthog`) continue;
		try {
			const value = JSON.parse(decodeURIComponent(trimmed.slice(eq + 1)));
			return value && typeof value === "object" ? value : null;
		} catch {
			return null;
		}
	}
	return null;
}

type RegistrationSdk = {
	register(properties: Record<string, unknown>): void;
	register_once(properties: Record<string, unknown>): void;
	get_property(key: string): unknown;
	persistence?: { load(): void };
};

/**
 * Each tab keeps its own copy of the cookie, and PostHog writes that whole copy
 * back on its next save. Reloading first picks up articles read in other tabs
 * and stops this tab's older copy from erasing them.
 */
function refreshStoredProperties(sdk: Pick<RegistrationSdk, "persistence">) {
	sdk.persistence?.load();
}

/** Attribution properties held by the loaded PostHog SDK. */
export function storedArticleAttribution(
	sdk: Pick<RegistrationSdk, "get_property" | "persistence">,
): ArticleAttribution {
	try {
		refreshStoredProperties(sdk);
		return articleAttribution(
			Object.fromEntries(
				[FIRST_ARTICLE_KEY, LAST_ARTICLE_KEY, ARTICLES_SEEN_KEY].map((key) => [
					key,
					sdk.get_property(key),
				]),
			),
		);
	} catch {
		return {};
	}
}

/**
 * Records the article at `pathname` as the last article read, the first if
 * none was recorded yet, and adds it to the list of articles seen.
 */
export function rememberBlogArticle(
	sdk: RegistrationSdk,
	pathname: string,
): string | null {
	const slug = blogArticleSlug(pathname);
	if (!slug) return null;
	try {
		refreshStoredProperties(sdk);
		sdk.register_once({ [FIRST_ARTICLE_KEY]: slug });
		const seen = seenList(sdk.get_property(ARTICLES_SEEN_KEY)).filter(
			(item) => item !== slug,
		);
		seen.push(slug);
		sdk.register({
			[LAST_ARTICLE_KEY]: slug,
			[ARTICLES_SEEN_KEY]: seen.slice(-MAX_ARTICLES_SEEN).join(","),
		});
	} catch {
		// Attribution is best effort and must never break the page.
	}
	return slug;
}

import type { WebsiteLocale } from "./registry";

/**
 * The website message catalogs carried over from apps/website. Metadata and
 * structured data still read their landing strings, so titles, descriptions
 * and schema stay identical to what search engines already index.
 */
const files = import.meta.glob<{ default: Record<string, string> }>("./locales/*/website/*.json", {
	eager: true,
});

export type Catalog = Record<string, string>;

export function catalog(locale: WebsiteLocale): Catalog {
	const out: Catalog = {};
	for (const [path, mod] of Object.entries(files)) {
		const match = /\.\/locales\/([^/]+)\/website\/([^/]+)\.json$/.exec(path);
		if (!match || match[1] !== locale) continue;
		for (const [key, value] of Object.entries(mod.default)) out[`${match[2]}:${key}`] = value;
	}
	return out;
}

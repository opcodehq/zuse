import type { WebsiteLocale } from "@/i18n/registry";
import de from "./directory.de.json";
import fr from "./directory.fr.json";
import ja from "./directory.ja.json";
import ko from "./directory.ko.json";
import zhHans from "./directory.zh-Hans.json";
import zhHant from "./directory.zh-Hant.json";

/**
 * Translated copy for /cloud-coding-agents. The English page keeps its copy
 * inline. `{name}` placeholders are filled by `fill`.
 */
export type DirectoryCopy = typeof zhHans;

export const DIRECTORY_COPY: Record<Exclude<WebsiteLocale, "en">, DirectoryCopy> = {
	fr,
	de,
	"zh-Hans": zhHans,
	"zh-Hant": zhHant,
	ja,
	ko,
};

export const fill = (
	template: string,
	values: Record<string, string | number>,
): string =>
	template.replace(/\{(\w+)\}/g, (match, key: string) =>
		key in values ? String(values[key]) : match,
	);

/** `2026-12-02` in `locale`: `2 décembre 2026`, `2026年12月2日`, and so on. */
export const directoryDate = (iso: string, locale: WebsiteLocale): string =>
	locale === "zh-Hans" || locale === "zh-Hant"
		? chineseDate(iso)
		: new Intl.DateTimeFormat(locale, { dateStyle: "long", timeZone: "UTC" }).format(new Date(`${iso}T00:00:00Z`));

/** `2026-12-02` -> `2026 年 12 月 2 日`. */
export const chineseDate = (iso: string): string => {
	const [y, m, d] = iso.split("-").map(Number);
	return `${y} 年 ${m} 月 ${d} 日`;
};

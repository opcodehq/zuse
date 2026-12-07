import type { ChineseLocale } from "@/lib/chinese-locales";
import zhHans from "./directory.zh-Hans.json";
import zhHant from "./directory.zh-Hant.json";

/**
 * Chinese copy for /cloud-coding-agents. The English page keeps its copy
 * inline. `{name}` placeholders are filled by `fill`.
 */
export type DirectoryCopy = typeof zhHans;

export const DIRECTORY_COPY: Record<ChineseLocale, DirectoryCopy> = {
	"zh-Hans": zhHans,
	"zh-Hant": zhHant,
};

export const fill = (
	template: string,
	values: Record<string, string | number>,
): string =>
	template.replace(/\{(\w+)\}/g, (match, key: string) =>
		key in values ? String(values[key]) : match,
	);

/** `2026-12-02` -> `2026 年 12 月 2 日`. */
export const chineseDate = (iso: string): string => {
	const [y, m, d] = iso.split("-").map(Number);
	return `${y} 年 ${m} 月 ${d} 日`;
};

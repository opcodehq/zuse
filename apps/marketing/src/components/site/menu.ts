import type { WebsiteLocale } from "@/i18n/registry";
import { marketingCopy } from "@/lib/copy/marketing-copy";
import { type IconName, pagePath, type Section, SECTIONS } from "@/lib/pages";
import {
	BLOG_PATH,
	CHANGELOG_PATH,
	CLOUD_AGENTS_DIRECTORY_PATH,
	DISCORD_URL,
	DOCS_START_URL,
	GITHUB_URL,
} from "@/lib/site";

/**
 * The header's dropdown menus. Product and Use cases come from lib/pages.ts;
 * every label is translated through lib/copy/marketing-copy.ts.
 */

export interface MenuItem {
	title: string;
	blurb: string;
	icon: IconName;
	href: string;
	soon?: boolean;
	external?: boolean;
}

export interface Menu {
	id: "product" | "use-cases" | "resources";
	columns: { label: string; items: MenuItem[] }[];
}

function fromSection(section: Section, locale: WebsiteLocale): Menu["columns"] {
	const copy = marketingCopy(locale);
	return copy.groups[section].map((group) => ({
		label: group.label,
		items: group.slugs.map((slug) => {
			const page = copy.pages[section][slug];
			if (!page || !SECTIONS[section].pages.some((p) => p.slug === slug)) {
				throw new Error(`Menu lists ${section}/${slug}, which has no page in lib/pages.ts`);
			}
			return { title: page.name, blurb: page.blurb, icon: page.icon, href: pagePath(section, slug), soon: page.soon };
		}),
	}));
}

/** Where each Resources item goes, in the order of RESOURCES_EN. */
const RESOURCE_LINKS: { icon: IconName; href: string; external?: boolean }[][] = [
	[
		{ icon: "book", href: DOCS_START_URL, external: true },
		{ icon: "pen", href: BLOG_PATH },
		{ icon: "list", href: CHANGELOG_PATH },
		{ icon: "table", href: CLOUD_AGENTS_DIRECTORY_PATH },
	],
	[
		{ icon: "terminal", href: "/developers" },
		{ icon: "branch", href: GITHUB_URL, external: true },
		{ icon: "chat", href: DISCORD_URL, external: true },
	],
];

export function menus(locale: WebsiteLocale): Menu[] {
	const resources = marketingCopy(locale).resources.columns.map((column, c) => ({
		label: column.label,
		items: column.items.map((item, i) => ({ ...item, ...RESOURCE_LINKS[c][i] })),
	}));
	return [
		{ id: "product", columns: fromSection("product", locale) },
		{ id: "use-cases", columns: fromSection("use-cases", locale) },
		{ id: "resources", columns: resources },
	];
}

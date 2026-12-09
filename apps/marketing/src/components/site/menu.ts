import { type IconName, pagePath, type Section, SECTIONS } from "@/lib/pages";
import {
	BLOG_PATH,
	CHANGELOG_PATH,
	CLOUD_AGENTS_DIRECTORY_PATH,
	DISCORD_URL,
	DOCS_START_URL,
	GITHUB_URL,
} from "@/lib/site";

/** The header's dropdown menus. Product and Use cases come from lib/pages.ts. */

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

function fromSection(section: Section): Menu["columns"] {
	const { pages, groups } = SECTIONS[section];
	return groups.map((group) => ({
		label: group.label,
		items: group.slugs.map((slug) => {
			const page = pages.find((p) => p.slug === slug);
			if (!page) throw new Error(`Menu lists ${section}/${slug}, which has no page in lib/pages.ts`);
			return { title: page.name, blurb: page.blurb, icon: page.icon, href: pagePath(section, slug), soon: page.soon };
		}),
	}));
}

export const MENUS: Menu[] = [
	{
		id: "product",
		columns: fromSection("product"),
	},
	{
		id: "use-cases",
		columns: fromSection("use-cases"),
	},
	{
		id: "resources",
		columns: [
			{
				label: "Learn",
				items: [
					{ title: "Docs", blurb: "Set up Zuse and your agents.", icon: "book", href: DOCS_START_URL, external: true },
					{ title: "Blog", blurb: "How we build, and what we learn.", icon: "pen", href: BLOG_PATH },
					{ title: "Changelog", blurb: "Everything new, every release.", icon: "list", href: CHANGELOG_PATH },
					{ title: "Compare agents", blurb: "Cloud coding agents, side by side.", icon: "table", href: CLOUD_AGENTS_DIRECTORY_PATH },
				],
			},
			{
				label: "Build",
				items: [
					{ title: "Developers", blurb: "The Zuse API and CLI.", icon: "terminal", href: "/developers" },
					{ title: "GitHub", blurb: "Open source under AGPL-3.0.", icon: "branch", href: GITHUB_URL, external: true },
					{ title: "Discord", blurb: "Talk to the team and other users.", icon: "chat", href: DISCORD_URL, external: true },
				],
			},
		],
	},
];

"use client";

import { languageNames } from "@zuse/i18n/registry";
import { useWebsiteMessages } from "@zuse/i18n/website/react";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { rememberWebsiteLanguage } from "@/lib/language-preference";
import {
	localesFor,
	localizedPath,
	splitLocalizedPath,
} from "@/lib/localized-pages";

/**
 * Plain, crawlable links to every shipped language version of the current
 * page. The navbar selector is a script-driven menu, so search engines need
 * these anchors to discover translated pages from the page itself.
 */
export function LanguageLinks() {
	const { message: t, locale } = useWebsiteMessages();
	const pathname = usePathname() ?? "/";
	const { path } = splitLocalizedPath(pathname);
	const locales = localesFor(path);
	if (locales.length < 2) return null;
	return (
		<nav aria-label={t("navigation:language")}>
			<ul className="flex flex-wrap items-center gap-x-4 gap-y-2">
				{locales.map((value) => (
					<li key={value}>
						<Link
							href={localizedPath(path, value)}
							hrefLang={value}
							lang={value}
							aria-current={value === locale ? "page" : undefined}
							onClick={() => rememberWebsiteLanguage(value)}
							className={
								value === locale
									? "text-heading text-xs leading-5 font-medium"
									: "text-muted-foreground hover:text-heading text-xs leading-5 font-medium hover:underline"
							}
						>
							{languageNames[value]}
						</Link>
					</li>
				))}
			</ul>
		</nav>
	);
}

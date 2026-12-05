import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import { AgentsStats } from "@/components/cloud-agents/agents-stats";
import { AgentsTable } from "@/components/cloud-agents/agents-table";
import { TABLE_COPY } from "@/components/cloud-agents/table-copy";
import { AgentsStructuredData } from "@/components/seo/agents-structured-data";
import { CHINESE_LOCALES, isChineseLocale } from "@/lib/chinese-locales";
import {
	AGENT_ROWS,
	CATEGORIES,
	CHECKED_ON,
	CORRECTIONS_EMAIL,
	DIRECTORY_META,
	REPUTATION_MAX,
	toTableRow,
} from "@/lib/cloud-agents";
import { chineseDate, DIRECTORY_COPY, fill } from "@/lib/copy/directory";
import { getSEO } from "@/lib/seo";
import { openGraphLocale } from "@/lib/website-localization";

export const dynamicParams = false;

export function generateStaticParams() {
	return CHINESE_LOCALES.map((locale) => ({ locale }));
}

type Params = Promise<{ locale: string }>;

const ENGLISH_PATH = "/cloud-coding-agents";

async function resolve(params: Params) {
	const { locale } = await params;
	if (!isChineseLocale(locale)) notFound();
	const copy = DIRECTORY_COPY[locale];
	const values = {
		count: AGENT_ROWS.length,
		date: chineseDate(CHECKED_ON),
	};
	return { locale, copy, values, path: `/${locale}${ENGLISH_PATH}` };
}

export async function generateMetadata({
	params,
}: {
	params: Params;
}): Promise<Metadata> {
	const { locale, copy, values, path } = await resolve(params);
	const metadata = getSEO({
		absoluteTitle: fill(copy.metaTitle, values),
		description: fill(copy.metaDescription, values),
		path,
		alternatesOf: ENGLISH_PATH,
	});
	return {
		...metadata,
		openGraph: { ...metadata.openGraph, locale: openGraphLocale(locale) },
	};
}

export default async function LocalizedCloudCodingAgentsPage({
	params,
}: {
	params: Params;
}) {
	const { locale, copy, values, path } = await resolve(params);
	const table = TABLE_COPY[locale];
	const rows = AGENT_ROWS.map(toTableRow);
	const hand = AGENT_ROWS.filter((r) => r.verification === "hand").length;
	return (
		<main className="journal-index agents-page">
			<AgentsStructuredData
				rows={AGENT_ROWS}
				path={path}
				title={copy.title}
				description={fill(copy.description, values)}
			/>
			<header className="journal-masthead agents-hero">
				<div className="agents-hero-copy">
					<p className="editorial-label">{fill(copy.eyebrow, values)}</p>
					<h1 className="mt-5 text-[clamp(2.75rem,6vw,5rem)] leading-none">
						{copy.heading}
						<span className="heading-accent text-primary">
							{copy.headingAccent}
						</span>
					</h1>
					<p className="mt-6 max-w-2xl text-base leading-7 text-muted-foreground">
						{copy.intro}
					</p>
					<p className="agents-stamp">
						{fill(copy.stampBefore, values)}
						<a
							href={`mailto:${CORRECTIONS_EMAIL}?subject=Cloud%20coding%20agents%20correction`}
						>
							{CORRECTIONS_EMAIL}
						</a>{" "}
						{copy.stampOr}{" "}
						<a
							href="https://github.com/opcodehq/zuse/issues/new?title=Cloud%20coding%20agents%20correction"
							rel="noopener"
						>
							{copy.openIssue}
						</a>
						{copy.stampAfter}
					</p>
					<p className="mt-3 max-w-2xl text-xs text-muted-foreground">
						{copy.rowNote}
					</p>
				</div>
				<AgentsStats
					copy={table}
					tools={AGENT_ROWS.length}
					hand={hand}
					categories={CATEGORIES.length}
					checked={values.date}
				/>
			</header>

			<section
				className="journal-section agents-section"
				aria-label={copy.tableAria}
			>
				<AgentsTable rows={rows} locale={locale} />
			</section>

			<section className="journal-section agents-method" id="method">
				<h2 className="journal-section-label font-mono">{copy.methodTitle}</h2>
				<div className="agents-method-grid">
					<div>
						<h3>{copy.levelsTitle}</h3>
						<p>{fill(copy.levels1, { ...values, hand })}</p>
						<p>
							{fill(copy.levels2, {
								...values,
								other: AGENT_ROWS.length - hand,
							})}
						</p>
						<p>{copy.levels3}</p>
					</div>
					<div>
						<h3>{copy.repTitle}</h3>
						<p>{copy.repIntro}</p>
						<ul>
							<li>
								<strong>{copy.repStars}</strong>
								{copy.repStarsBody}
							</li>
							<li>
								<strong>{copy.repHn}</strong>
								{copy.repHnBefore}{" "}
								<a href="https://hn.algolia.com/api" rel="noopener">
									HN Algolia API
								</a>
								{copy.repHnAfter}
							</li>
						</ul>
						<p className="agents-formula">
							{copy.formula1}
							<br />
							{copy.formula2}
						</p>
						<p>
							{fill(copy.repMax, {
								stars: REPUTATION_MAX.stars.toLocaleString("en-US"),
								hn: REPUTATION_MAX.hnStories,
							})}
						</p>
					</div>
					<div>
						<h3>{copy.columnsTitle}</h3>
						<dl className="agents-defs">
							{copy.defs.map(([term, definition]) => (
								<div key={term} className="contents">
									<dt>{term}</dt>
									<dd>{definition}</dd>
								</div>
							))}
						</dl>
					</div>
				</div>
				<p className="agents-footnote">
					{fill(copy.footLeftOut, {
						count: DIRECTORY_META.excluded.length,
						ids: DIRECTORY_META.excluded.map((e) => e.id).join(", "),
						categories: CATEGORIES.map((c) => table.categories[c]).join("、"),
					})}{" "}
					<a href="https://orble.tech/sandboxes" rel="noopener">
						{copy.footOrble}
					</a>
					{copy.footMore}
					<Link href="/blog/best-cloud-coding-agents" hrefLang="en">
						{copy.footBest}
					</Link>
					{copy.footAnd}
					<Link href="/blog/open-source-cloud-agents" hrefLang="en">
						{copy.footOss}
					</Link>
					{copy.footEnd}
				</p>
			</section>
		</main>
	);
}

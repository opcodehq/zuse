import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import { ChangelogNotes } from "@/components/changelog-notes";
import { Container } from "@/components/container";
import { PageStructuredData } from "@/components/seo/page-structured-data";
import changelogData from "@/content/changelog.json";
import { type ChangeRelease, formatReleaseDate } from "@/lib/changelog-arcade";
import { changelogPath } from "@/lib/changelog-routes";
import { getSEO } from "@/lib/seo";

const releases = () => changelogData as ChangeRelease[];

export const dynamicParams = false;

export function generateStaticParams(): { version: string }[] {
	return releases().map((release) => ({ version: release.version }));
}

export async function generateMetadata({
	params,
}: {
	params: Promise<{ version: string }>;
}): Promise<Metadata> {
	const { version } = await params;
	const release = releases().find((item) => item.version === version);
	if (!release) notFound();
	const when = release.date ? ` (${formatReleaseDate(release.date)})` : "";
	return getSEO({
		title: `Zuse ${release.version}`,
		description: `Explore Zuse ${release.version}${when}: new features, improvements, and bug fixes for local and cloud coding agents. Read the full release notes.`,
		path: changelogPath(release.version),
	});
}

export default async function ChangelogVersionPage({
	params,
}: {
	params: Promise<{ version: string }>;
}) {
	const { version } = await params;
	const release = releases().find((item) => item.version === version);
	if (!release) notFound();
	const path = changelogPath(release.version);
	const when = release.date ? ` (${formatReleaseDate(release.date)})` : "";
	const name = `Zuse ${release.version}`;
	const description = `Explore Zuse ${release.version}${when}: new features, improvements, and bug fixes for local and cloud coding agents. Read the full release notes.`;

	return (
		<main className="w-full">
			<PageStructuredData
				type="WebPage"
				path={path}
				name={`${name} | Zuse`}
				description={description}
			/>
			<Container className="flex flex-col py-16">
				<p className="editorial-label">
					<Link href="/changelog" className="hover:text-primary">
						Change Log
					</Link>
				</p>
				<h1 className="text-heading mt-4 text-4xl tracking-tight">
					Zuse {release.version}
				</h1>
				<time
					dateTime={release.date ?? undefined}
					className="text-muted-foreground mt-2 font-mono text-sm"
				>
					{formatReleaseDate(release.date)}
				</time>
				<ChangelogNotes releases={[release]} />
			</Container>
		</main>
	);
}

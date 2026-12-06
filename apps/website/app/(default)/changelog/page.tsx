import Link from "next/link";
import { ArcadeChangelog } from "@/components/changelog-arcade/arcade-changelog";
import { ChangelogNotes } from "@/components/changelog-notes";
import { Container } from "@/components/container";
import { PageMasthead } from "@/components/page-masthead";
import { PageStructuredData } from "@/components/seo/page-structured-data";
import changelogData from "@/content/changelog.json";
import { type ChangeRelease, formatReleaseDate } from "@/lib/changelog-arcade";
import { CHANGELOG_INDEX_FULL_NOTES, changelogPath } from "@/lib/changelog-routes";
import { getSEO } from "@/lib/seo";

const TITLE = "Change Log";
const DESCRIPTION = "Explore Zuse release notes, new features, improvements, and bug fixes for local and cloud coding agents, grouped by product version.";

export const metadata = getSEO({
	title: TITLE,
	description: DESCRIPTION,
	path: "/changelog",
});

export default function ChangelogPage() {
	const releases = changelogData as ChangeRelease[];
	const latest = releases.slice(0, CHANGELOG_INDEX_FULL_NOTES);
	const older = releases.slice(CHANGELOG_INDEX_FULL_NOTES);

	return (
		<main className="w-full">
			<PageStructuredData
				type="CollectionPage"
				path="/changelog"
				name={`${TITLE} | Zuse`}
				description={DESCRIPTION}
			/>
			<PageMasthead
				eyebrow="Release notes"
				title="Every release, framed."
				description="Pick a release to see everything that landed in it. Older notes live on their own pages so this index stays lighter for crawlers."
			/>

			<ArcadeChangelog releases={releases} />

			<Container className="flex flex-col pb-24">
				<h2 className="text-heading mt-16 font-mono text-xs font-semibold tracking-wide uppercase">
					Latest patch notes
				</h2>
				<ChangelogNotes releases={latest} headingAsLink />
				{older.length > 0 ? (
					<section className="mt-16">
						<h2 className="text-heading font-mono text-xs font-semibold tracking-wide uppercase">
							Earlier releases
						</h2>
						<p className="text-muted-foreground mt-3 max-w-2xl text-sm leading-6">
							Full notes for every earlier release are kept at their own URL.
						</p>
						<ul className="mt-6 grid gap-3">
							{older.map((release) => (
								<li key={release.version}>
									<Link
										href={changelogPath(release.version)}
										className="text-heading hover:text-primary font-mono text-sm"
									>
										{release.version}
										{release.date ? (
											<span className="text-muted-foreground">
												{" "}
												· {formatReleaseDate(release.date)}
											</span>
										) : null}
									</Link>
								</li>
							))}
						</ul>
					</section>
				) : null}
			</Container>
		</main>
	);
}

import Link from "next/link";
import { Button } from "@/components/button";
import { PageMasthead } from "@/components/page-masthead";
import { JsonLd } from "@/components/seo/json-ld";
import { getSEO } from "@/lib/seo";
import { GITHUB_URL } from "@/lib/site";
import { TEAM_FAQ, TEAM_SETUP_URL } from "@/lib/teams";

export const metadata = getSEO({
	title: "Teams FAQ: access, billing, and data",
	description:
		"Answers for engineering leads evaluating Zuse: where code runs, agent accounts, shared workspaces, spending caps, and security practices.",
	path: "/teams/faq",
});

export default function TeamsFAQPage() {
	return (
		<main>
			<JsonLd
				data={{
					"@context": "https://schema.org",
					"@type": "FAQPage",
					mainEntity: TEAM_FAQ.map((faq) => ({
						"@type": "Question",
						name: faq.question,
						acceptedAnswer: { "@type": "Answer", text: faq.answer },
					})),
				}}
			/>
			<PageMasthead
				eyebrow="Zuse for teams / CTO FAQ"
				title="Know what you’re bringing into your team."
				description="How workspaces share context, where code runs, and what your cloud bill covers."
				artwork="observatory"
			/>
			<div className="px-5 py-10 md:px-16">
				<Link
					href="/teams"
					className="inline-flex min-h-11 items-center text-sm text-primary underline underline-offset-4"
				>
					← Back to Zuse for teams
				</Link>
				<section className="mt-6" aria-label="Frequently asked questions">
					{TEAM_FAQ.map((faq) => (
						<details
							key={faq.id}
							id={faq.id}
							className="group scroll-mt-20 border-b border-dotted border-border py-6"
						>
							<summary className="flex min-h-11 cursor-pointer list-none items-center justify-between gap-5 text-lg font-medium text-heading [&::-webkit-details-marker]:hidden">
								<h2 className="text-xl">{faq.question}</h2>
								<span
									aria-hidden="true"
									className="shrink-0 font-mono text-primary group-open:rotate-45"
								>
									+
								</span>
							</summary>
							<p className="mt-4 max-w-2xl text-sm leading-7 text-muted-foreground">
								{faq.answer}
							</p>
							<Link
								href={faq.href}
								className="mt-3 inline-flex min-h-11 items-center text-sm text-primary underline underline-offset-4"
							>
								{faq.linkLabel}
							</Link>
						</details>
					))}
				</section>
				<aside
					className="mt-12 rounded-lg bg-card p-6 md:p-8"
					aria-labelledby="review-title"
				>
					<h2 id="review-title" className="text-2xl">
						Review it with your team.
					</h2>
					<p className="mt-4 max-w-xl text-sm leading-7 text-muted-foreground">
						Read the source, check the data policies, or bring your requirements
						to a setup call.
					</p>
					<div className="mt-5 flex flex-wrap gap-x-6 gap-y-2 text-sm text-primary">
						{[
							{ href: GITHUB_URL, label: "Source code" },
							{ href: "/security", label: "Security" },
							{ href: "/privacy", label: "Privacy" },
							{ href: "/subprocessors", label: "Subprocessors" },
						].map((link) => (
							<Link
								key={link.href}
								href={link.href}
								className="inline-flex min-h-11 items-center underline underline-offset-4"
							>
								{link.label}
							</Link>
						))}
					</div>
					<div className="mt-6">
						<Button
							text="Book a team setup call"
							href={TEAM_SETUP_URL}
							showIcon={false}
						/>
					</div>
				</aside>
			</div>
		</main>
	);
}

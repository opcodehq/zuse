import { ArrowRight, Check, Users } from "lucide-react";
import Link from "next/link";
import { Button } from "@/components/button";
import { PageMasthead } from "@/components/page-masthead";
import { PRICING_PLANS } from "@/lib/pricing";
import { getSEO } from "@/lib/seo";
import { TEAM_FEATURES, TEAM_SETUP_URL } from "@/lib/teams";

export const metadata = getSEO({
	title: "Coding agents for your whole team",
	description:
		"Shared agent chats, shared setup, and one cloud bill. Bring your engineering team to Zuse with pooled machine minutes and no per-seat charge.",
	path: "/teams",
});

const steps = [
	[
		"Bring a real task",
		"Pick a repository and a small change your team already needs to ship.",
	],
	[
		"Set up the workspace",
		"Invite a teammate, connect your agents, and choose the shared tools and spending limits.",
	],
	[
		"Make the first handoff",
		"Run a cloud task, review the changes together, and have your teammate continue the chat.",
	],
];

export default function TeamsPage() {
	return (
		<main>
			<PageMasthead
				eyebrow="Zuse for teams"
				title={
					<>
						Your team’s agents.
						<br />
						<span className="heading-accent text-primary">
							One place to work.
						</span>
					</>
				}
				description="Share the conversation, the tools, and the cloud bill. Give your engineering team a workspace where anyone with access can pick up the next task."
				artwork="handoff"
			/>
			<section
				className="border-b border-dotted border-border px-5 py-8 md:px-16"
				aria-label="Get started"
			>
				<div className="flex flex-wrap items-center gap-5">
					<Button
						text="Book a team setup call"
						href={TEAM_SETUP_URL}
						icon={<Users size={18} aria-hidden="true" />}
					/>
					<Link
						href="/teams/faq"
						className="inline-flex min-h-11 items-center gap-2 text-sm underline underline-offset-4"
					>
						Read the CTO FAQ <ArrowRight size={16} aria-hidden="true" />
					</Link>
				</div>
				<p className="mt-4 text-sm text-muted-foreground">
					15 minutes with the founder. Bring a repository and a teammate.
				</p>
			</section>

			<section
				className="px-5 py-14 md:px-16 md:py-20"
				aria-labelledby="workflow-title"
			>
				<p className="editorial-label">Built for the handoff</p>
				<h2 id="workflow-title" className="mt-4 max-w-xl text-3xl md:text-4xl">
					The context stays with the work.
				</h2>
				<p className="mt-5 max-w-2xl text-muted-foreground">
					When a task changes hands, the next person needs the conversation, the
					tools, and the changes. Keep them together in your team workspace.
				</p>
				<ol
					className="mt-10 grid gap-3 md:grid-cols-3"
					aria-label="Team task workflow"
				>
					{[
						"Start a cloud task",
						"Review the conversation and diff",
						"A teammate continues the chat",
					].map((label, i) => (
						<li
							key={label}
							className="flex items-start gap-4 rounded-lg bg-card p-5"
						>
							<span className="font-mono text-sm text-primary">0{i + 1}</span>
							<span className="text-sm leading-6">{label}</span>
						</li>
					))}
				</ol>
				<div className="mt-12 grid md:grid-cols-2">
					{TEAM_FEATURES.map((feature) => (
						<article
							key={feature.label}
							className="border-t border-dotted border-border py-8 md:pr-10"
						>
							<p className="editorial-label">{feature.label}</p>
							<h3 className="mt-3 text-2xl">{feature.title}</h3>
							<p className="mt-4 max-w-md text-sm leading-7 text-muted-foreground">
								{feature.body}
							</p>
						</article>
					))}
				</div>
			</section>

			<section
				className="border-y border-dotted border-border"
				aria-labelledby="team-pricing"
			>
				<div className="px-5 py-10 md:px-16">
					<p className="editorial-label">Pay for cloud computers</p>
					<h2 id="team-pricing" className="mt-4 text-3xl md:text-4xl">
						One pool of minutes. No seat charge.
					</h2>
					<p className="mt-5 max-w-2xl text-muted-foreground">
						Your workspace shares its compute allowance. Model usage stays on
						the agent accounts you connect, billed separately by those services.
					</p>
				</div>
				<div className="grid md:grid-cols-2">
					{PRICING_PLANS.filter((plan) => !plan.download).map((plan) => (
						<article
							key={plan.name}
							className="pricing-card border-t border-dotted border-border"
						>
							<h3 className="text-2xl">{plan.name}</h3>
							<p className="mt-5">
								<span className="font-mono text-5xl text-primary">
									{plan.price}
								</span>
								<span className="ml-2 text-sm text-muted-foreground">
									/ month · USD
								</span>
							</p>
							<p className="mt-4 text-sm text-muted-foreground">
								{plan.summary}
							</p>
							<ul className="my-7 space-y-3">
								{plan.features.map((feature) => (
									<li key={feature} className="flex gap-3 text-sm leading-6">
										<Check
											size={16}
											className="mt-1 shrink-0 text-primary"
											aria-hidden="true"
										/>
										{feature}
									</li>
								))}
							</ul>
							<Link
								href="/pricing"
								className="inline-flex min-h-11 items-center text-sm underline underline-offset-4"
							>
								Full plan details
							</Link>
						</article>
					))}
				</div>
				<p className="px-5 py-6 text-sm text-muted-foreground md:px-16">
					More running computers use more minutes. The eligible $1 Cloud trial
					renews at $20/month after seven days. Need a larger allowance or
					invoicing?{" "}
					<Link href={TEAM_SETUP_URL} className="underline underline-offset-4">
						Talk through your setup.
					</Link>
				</p>
			</section>

			<section
				id="setup"
				className="px-5 py-14 md:px-16 md:py-20"
				aria-labelledby="setup-title"
			>
				<p className="editorial-label">Your first team session</p>
				<h2 id="setup-title" className="mt-4 text-3xl md:text-4xl">
					Leave with a task moving.
				</h2>
				<ol className="mt-8">
					{steps.map(([title, body], i) => (
						<li
							key={title}
							className="grid gap-3 border-b border-dotted border-border py-6 sm:grid-cols-[3rem_1fr]"
						>
							<span className="font-mono text-sm text-primary">0{i + 1}</span>
							<div>
								<h3 className="text-xl">{title}</h3>
								<p className="mt-2 max-w-xl text-sm leading-7 text-muted-foreground">
									{body}
								</p>
							</div>
						</li>
					))}
				</ol>
				<div className="mt-10 flex flex-wrap items-center gap-5">
					<Button
						text="Book a team setup call"
						href={TEAM_SETUP_URL}
						showIcon={false}
					/>
					<Link
						href="/teams/faq"
						className="inline-flex min-h-11 items-center text-sm underline underline-offset-4"
					>
						Questions about access, costs, or data?
					</Link>
				</div>
			</section>
		</main>
	);
}

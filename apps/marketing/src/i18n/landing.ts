import type { WebsiteLocale } from "./registry";

/**
 * Visible copy for the landing page, per locale. Metadata, the FAQ and
 * structured data come from the shared catalogs (src/i18n/locales) so they
 * match what search engines already index; this file is only the page's own
 * words. Product UI inside the demos stays in English, as the app ships.
 */
export interface LandingCopy {
	badge: string;
	title: string;
	subtitle: string;
	docs: string;
	delegateEyebrow: string;
	delegateTitle: string;
	delegateBody: string;
	delegateCards: { title: string; body: string }[];
	platformEyebrow: string;
	platformTitle: string;
	platformBody: string;
	platformTiles: { title: string; body: string }[];
	workflowTitle: string;
	workflowBody: string;
	quickstart: string;
	tabsTitle: string;
	tabsBody: string;
	tabs: { title: string; body: string }[];
	/** Guides linked under the feature tabs; English only, since the guides are. */
	tabsGuides?: { label: string; links: { text: string; href: string }[] };
	pillarsTitle: string;
	pillarsBody: string;
	pillars: { title: string; body: string }[];
	faqTitle: string;
	faqMore: [before: string, docs: string, middle: string, after: string];
	finalTitle: string;
	finalBody: string;
	pricing: string;
}

export const LANDING_EN: LandingCopy = {
	badge: "Zuse Cloud is in beta",
	title: "The workspace for your coding agents.",
	subtitle:
		"Run {agents} in parallel. Build locally or in the cloud, review every change, and ship from anywhere.",
	docs: "Read the docs",
	delegateEyebrow: "Zuse Cloud",
	delegateTitle: "Delegate from anywhere. Ship from everywhere.",
	delegateBody:
		"Tag @zuse in Slack, Linear, or GitHub. Your coding agents take it from there — running in the cloud and delivering changes ready for review, even when your laptop is closed.",
	delegateCards: [
		{
			title: "Assign from anywhere",
			body: "Slack, Linear, GitHub, GitLab or your phone. Ask where the work already lives.",
		},
		{
			title: "Any agent, in the cloud",
			body: "Claude Code, Codex, Gemini or OpenCode, each on a fresh Linux computer.",
		},
		{
			title: "Review what comes back",
			body: "A pull request with a summary and passing checks. Merge it, comment, or send it back.",
		},
	],
	platformEyebrow: "Platform",
	platformTitle: "Everything around your agents, built in.",
	platformBody: "Put work on a schedule, connect the tools your team already uses, and keep going from the cloud or your phone.",
	platformTiles: [
		{
			title: "Automations",
			body: "Run agents on a schedule, a webhook or a new issue. Zuse sets up the workspace, does the work and reports back.",
		},
		{
			title: "Plugins",
			body: "Slack, Linear, GitHub, Notion, Sentry and more. Agents read the ticket, the thread and the error before they start.",
		},
		{
			title: "Zappers",
			body: "Orchestrators that split a goal into threads across your agents and ping you only when they need you.",
		},
		{
			title: "iOS and Android",
			body: "Follow every run from your phone. Get notified when it's ready, approve what needs you, and merge from anywhere.",
		},
	],
	workflowTitle: "Get days of work done in an afternoon.",
	workflowBody:
		"One prompt in, a reviewed pull request out. Zuse splits the work across your agents, keeps each one in its own worktree, and checks the result before it reaches you.",
	quickstart: "Read the quickstart",
	tabsTitle: "One repo, many agents, no lost context.",
	tabsBody: "Watch the parts that make it work. Pick any of them to replay it.",
	tabs: [
		{
			title: "Run agents in parallel",
			body: "Every task gets its own branch and Git worktree, so several agents can work on one repository without stepping on each other.",
		},
		{
			title: "Hand off between agents",
			body: "Hit a usage limit or want a second opinion? Continue in another agent with the plan, transcript and changed files attached.",
		},
		{
			title: "Review before it ships",
			body: "See every changed file and diff, choose what goes into the commit, push, and open the pull request from one place.",
		},
		{
			title: "Local, cloud, or your phone",
			body: "Run on your machine or move a thread to an isolated cloud computer, then follow along and get notified on your phone.",
		},
	],
	tabsGuides: {
		label: "Guides",
		links: [
			{ text: "Run agents in parallel", href: "/blog/run-multiple-claude-code-agents-in-parallel" },
			{ text: "Resume in another agent after a usage limit", href: "https://docs.zuse.sh/how-to/resume-with-another-provider" },
			{ text: "Review changes before you merge", href: "https://docs.zuse.sh/how-to/local-review-changes" },
		],
	},
	pillarsTitle: "Yours, end to end.",
	pillarsBody: "Your agents, your subscriptions, your code. Zuse is the open source layer that keeps them organized.",
	pillars: [
		{ title: "Open source", body: "AGPL-3.0 and built in the open. Read every line, run it yourself, send a patch." },
		{
			title: "No token markup",
			body: "Sign in with the Claude, Codex or Gemini plans you already pay for. Zuse never resells tokens.",
		},
		{
			title: "Isolated by default",
			body: "Every task gets its own worktree locally, or its own fresh cloud computer for the repo you connect.",
		},
		{
			title: "Everywhere you work",
			body: "macOS, Windows and Linux, cloud chats in the browser, and iPhone and Android to follow along.",
		},
	],
	faqTitle: "Questions.",
	faqMore: ["More in the ", "docs", " or on ", "."],
	finalTitle: "Your next pull request starts here.",
	finalBody: "Free on your machine. Zuse Cloud is $1 for the first week.",
	pricing: "See pricing",
};

/** Filled per locale in landing-translations.ts; English until a locale ships. */
import { LANDING_TRANSLATIONS } from "./landing-translations";

export function landingCopy(locale: WebsiteLocale): LandingCopy {
	return locale === "en" ? LANDING_EN : (LANDING_TRANSLATIONS[locale] ?? LANDING_EN);
}

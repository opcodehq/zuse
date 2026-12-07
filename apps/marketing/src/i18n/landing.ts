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
	agentsLabel: string;
	anyAcp: string;
	workflowTitle: string;
	workflowBody: string;
	quickstart: string;
	tabsTitle: string;
	tabsBody: string;
	tabs: { title: string; body: string }[];
	tryTitle: string;
	tryBody: string;
	playground: {
		agents: string;
		task: string;
		tasks: string[];
		/** Button label for one agent. */
		runOne: string;
		/** Button label for several; `{n}` is the count. */
		runMany: string;
		stop: string;
		again: string;
		steps: string[];
		waiting: string;
		working: string;
		worktree: string;
	};
	pillarsTitle: string;
	pillarsBody: string;
	star: string;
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
		"Run Claude Code, Codex and Gemini side by side, each on its own branch. Review every change, then ship it from your desk or your phone.",
	docs: "Read the docs",
	agentsLabel: "Works with the agents you already use",
	anyAcp: "+ any ACP agent",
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
	tryTitle: "Give one task to several agents.",
	tryBody:
		"Pick your agents and a task, then press Run. Each one works on its own branch, so you keep the best result and drop the rest.",
	playground: {
		agents: "Agents",
		task: "Task",
		tasks: ["Fix the flaky upload test", "Add rate limiting to the API", "Migrate the settings page to React 19"],
		runOne: "Run 1 agent",
		runMany: "Run {n} agents",
		stop: "Stop",
		again: "Try another",
		steps: ["Reading the codebase", "Writing the change", "Running tests", "Ready for review"],
		waiting: "Waiting for a task",
		working: "Working…",
		worktree: "Own worktree",
	},
	pillarsTitle: "Yours, end to end.",
	pillarsBody: "Your agents, your subscriptions, your code. Zuse is the open source layer that keeps them organized.",
	star: "Star on GitHub",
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
	finalTitle: "Start running your agents today.",
	finalBody: "Free on your machine. Zuse Cloud is $1 for the first week.",
	pricing: "See pricing",
};

/** Filled per locale in landing-translations.ts; English until a locale ships. */
import { LANDING_TRANSLATIONS } from "./landing-translations";

export function landingCopy(locale: WebsiteLocale): LandingCopy {
	return locale === "en" ? LANDING_EN : (LANDING_TRANSLATIONS[locale] ?? LANDING_EN);
}

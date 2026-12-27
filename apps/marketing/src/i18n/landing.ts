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
	talkEyebrow: string;
	talkTitle: string;
	talkBody: string;
	/** Recurring work, memory, and the Intern's own computer, in that order. */
	stories: { title: string; body: string }[];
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
	badge: "New: AI Interns with shared team memory",
	title: "AI interns for your engineering team.",
	subtitle:
		"Hand them tickets in Slack, Linear or GitHub. They work on {agents} on their own cloud computers and come back with pull requests for you to review.",
	docs: "Read the docs",
	talkEyebrow: "Interns in Slack",
	talkTitle: "Ask a question. Get it fixed.",
	talkBody: "Mention an Intern by name in Slack. It finds the cause in your code, answers in the thread, and opens the pull request when you say go.",
	stories: [
		{
			title: "Ask once. It happens every week.",
			body: "Tell an Intern what you want and when. It sets up the automation itself, does the work each time, and stays quiet when there's nothing to say.",
		},
		{
			title: "Tell one Intern once. It remembers.",
			body: "Each Intern writes down your decisions and how your team works, then uses them weeks later. Its notes are files you can read, and earlier versions are kept.",
		},
		{
			title: "It tries the change before you do.",
			body: "In the cloud, an Intern's work runs on its own Linux computer. It can start your app, click through the change in a browser, and you can watch the screen live.",
		},
	],
	delegateEyebrow: "How it works",
	delegateTitle: "Hand off a ticket. Get back a pull request.",
	delegateBody:
		"Tag @zuse in Slack or Linear, or @zusehq on GitHub, the way you'd brief a new hire. An Intern reads the thread, picks the right agent, and keeps working in the cloud after you close your laptop.",
	delegateCards: [
		{
			title: "Brief them where you work",
			body: "Slack, Linear, GitHub, GitLab or your phone. Write the task where it already lives.",
		},
		{
			title: "They get their own computer",
			body: "Every task runs on a fresh Linux computer, in Claude Code, Codex, Gemini or OpenCode.",
		},
		{
			title: "You review, they revise",
			body: "A pull request with a summary and passing checks. Merge it, comment, or send it back for another pass.",
		},
	],
	platformEyebrow: "Always on",
	platformTitle: "Interns that don't wait to be asked.",
	platformBody: "Put them on a schedule, let them watch your team's channels, and check in from your phone.",
	platformTiles: [
		{
			title: "Started by anything",
			body: "A schedule, a new Sentry issue, a webhook or a release branch. An Intern sets up the workspace, does the work and reports back.",
		},
		{
			title: "Plugged into your tools",
			body: "Slack, Discord, Linear, GitHub, Notion, Sentry and more. They read the ticket, the thread and the error before they start.",
		},
		{
			title: "Goals, not just tickets",
			body: "Give an Intern a whole goal. It splits the work into threads across your agents and pings you only when it needs you.",
		},
		{
			title: "In your pocket",
			body: "Check on your interns from iPhone or Android. Get notified when work is ready, answer their questions, and merge from anywhere.",
		},
	],
	workflowTitle: "Days of work, done in an afternoon.",
	workflowBody:
		"One brief in, a reviewed pull request out. The work is split across agents, each in its own worktree, and checked before it reaches you.",
	quickstart: "Read the quickstart",
	tabsTitle: "Watch them work. Step in any time.",
	tabsBody: "Every Intern works on its own branch in the Zuse app. Pick any part to replay it.",
	tabs: [
		{
			title: "Many at once",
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
	pillarsBody: "Your interns run on the model plans you already pay for, against code you control. Zuse is the open source layer that manages them.",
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
	finalTitle: "Your first intern starts today.",
	finalBody: "Free on your own computer. Zuse Cloud is $1 for the first week.",
	pricing: "See pricing",
};

/** Filled per locale in landing-translations.ts; English until a locale ships. */
import { LANDING_TRANSLATIONS } from "./landing-translations";

export function landingCopy(locale: WebsiteLocale): LandingCopy {
	return locale === "en" ? LANDING_EN : (LANDING_TRANSLATIONS[locale] ?? LANDING_EN);
}

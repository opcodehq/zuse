/**
 * Product and use-case pages. One entry here gives a page at /product/<slug>
 * or /use-cases/<slug>, a row in the header menu and a sitemap entry.
 *
 * To add a page: add an entry, pick an `icon` from components/pages/icons.ts
 * and an `art` from components/pages/PageArt.astro. To launch a "soon" page,
 * delete its `soon` flag.
 */

export type IconName =
	| "agents"
	| "cloud"
	| "clock"
	| "bolt"
	| "phone"
	| "team"
	| "review"
	| "handoff"
	| "plug"
	| "cursor"
	| "device"
	| "bug"
	| "layers"
	| "wrench"
	| "spark"
	| "book"
	| "pen"
	| "list"
	| "table"
	| "code"
	| "terminal"
	| "branch"
	| "chat";

/** The picture at the top of a page. Each one is drawn in PageArt.astro. */
export type ArtName =
	| "parallel"
	| "cloud"
	| "automations"
	| "interns"
	| "phones"
	| "team"
	| "review"
	| "handoff"
	| "plugins"
	| "computer"
	| "devices"
	| "workflow";

export interface Point {
	title: string;
	body: string;
	icon?: IconName;
}

export type Tone = "ok" | "wait" | "work" | "lit" | "muted";

export interface StoryMessage {
	/** A first name from the cast in Story.astro, or an agent: "Claude Code", "Codex", "Gemini", "OpenCode", "Zuse". */
	who: string;
	time?: string;
	text: string;
	/** A small chip on the right, e.g. "Steered", "Approved". */
	tag?: string;
	tone?: Tone;
}

export interface StoryRow {
	label: string;
	/** Second line under the label. */
	detail?: string;
	/** Right-hand status, e.g. "Running", "2 PRs". */
	value?: string;
	tone?: Tone;
	/** Agent or tool mark: claude, codex, gemini, opencode, slack, linear, github, gitlab, notion, zuse. */
	brand?: string;
	icon?: IconName;
}

/** The picture in a story card: one small window from the product. */
export type StoryScene =
	| { kind: "thread"; title: string; meta?: string; people?: string[]; messages: StoryMessage[] }
	| { kind: "list"; title: string; meta?: string; rows: StoryRow[]; foot?: string };

export interface Story {
	title: string;
	body: string;
	scene: StoryScene;
}

/** The longer explanation for a page: the idea, then moments that show it. */
export interface PageStory {
	/** Two or three sentences: the problem and the idea, in plain words. */
	lead: string;
	/** Four, shown two by two. */
	stories: Story[];
}

export interface Page {
	slug: string;
	/** Menu row and page eyebrow. */
	name: string;
	/** One line, under the name in the menu. */
	blurb: string;
	icon: IconName;
	/** Not shipped yet: the menu and page say "Soon". */
	soon?: boolean;
	seoTitle: string;
	seoDescription: string;
	title: string;
	body: string;
	art: ArtName;
	/** Three steps, in order. */
	steps: [Point, Point, Point];
	faq: { q: string; a: string }[];
	/** Other pages to suggest, as "product/<slug>" or "use-cases/<slug>". */
	related: string[];
}

export type Section = "product" | "use-cases";

/* ------------------------------------------------------------------ */
/* Product                                                             */
/* ------------------------------------------------------------------ */

export const PRODUCT_GROUPS: { label: string; slugs: string[] }[] = [
	{ label: "Run agents", slugs: ["parallel-agents", "cloud", "automations", "interns", "mobile", "teams"] },
	{ label: "Build and ship", slugs: ["review", "handoff", "plugins", "computer-use", "simulators"] },
];

export const PRODUCT_PAGES: Page[] = [
	{
		slug: "parallel-agents",
		name: "Parallel agents",
		blurb: "Claude Code, Codex and more, at once.",
		icon: "agents",
		seoTitle: "Run coding agents in parallel",
		seoDescription:
			"Run Claude Code, Codex, Gemini and OpenCode side by side on one repository. Every task gets its own branch and Git worktree.",
		title: "Many agents, one repo, no collisions.",
		body: "Every task gets its own branch and Git worktree, so Claude Code, Codex, Gemini and OpenCode can work on the same repository at once without touching each other's files.",
		art: "parallel",
		steps: [
			{ title: "Start a task", body: "Write what you want. Zuse makes a branch and a worktree for it." },
			{ title: "Start another", body: "Pick any agent you have a plan for. Each one gets its own copy of the repo." },
			{ title: "Merge what's good", body: "Review each diff on its own and open one pull request per task." },
		],
		faq: [
			{
				q: "Do I need API keys?",
				a: "No. Zuse signs in with your Claude, ChatGPT or Gemini plan and never resells tokens. API keys work too.",
			},
			{
				q: "How many agents can run at once?",
				a: "As many as your machine and plans allow. On Zuse Cloud each task gets its own computer.",
			},
		],
		related: ["product/handoff", "product/cloud", "use-cases/migrations"],
	},
	{
		slug: "cloud",
		name: "Zuse Cloud",
		blurb: "Keeps working with your laptop closed.",
		icon: "cloud",
		seoTitle: "Zuse Cloud: coding agents on their own computers",
		seoDescription:
			"Run Claude Code, Codex, Gemini or OpenCode on a fresh Linux computer for each task. Assign work from Slack, Linear, GitHub or your phone.",
		title: "A fresh computer for every task.",
		body: "Send a task to the cloud and it runs on its own Linux computer with your repo, setup and secrets. Close the laptop; the pull request will be waiting.",
		art: "cloud",
		steps: [
			{ title: "Assign it", body: "From the app, Slack, Linear, GitHub, GitLab or your phone." },
			{ title: "It runs on its own computer", body: "Your repo is cloned, setup runs, and the agent gets to work." },
			{ title: "Review the pull request", body: "Merge it, comment, or send it back with notes." },
		],
		faq: [
			{
				q: "What does it cost?",
				a: "$1 for the first week, then a monthly plan with a pool of computer minutes. Model usage stays on your own plans.",
			},
			{
				q: "Is my code kept?",
				a: "Each computer is created for its task. See the security page for how code and secrets are handled.",
			},
		],
		related: ["product/automations", "product/mobile", "use-cases/ship-from-anywhere"],
	},
	{
		slug: "automations",
		name: "Automations",
		blurb: "Agents that start before you ask.",
		icon: "clock",
		seoTitle: "Automations: coding agents on a schedule",
		seoDescription:
			"Run coding agents on a schedule, a webhook, a Slack message or a GitHub event. Zuse sets up the workspace, does the work and reports back.",
		title: "Agents that start before you ask.",
		body: "Save a task once and let it run every weekday, on a webhook, on a new Slack message or a GitHub event. Zuse sets up the workspace, does the work and tells you how it went.",
		art: "automations",
		steps: [
			{ title: "Write the task", body: "The same instructions you'd give an agent, saved with an agent and a project." },
			{ title: "Pick a trigger", body: "A schedule, a webhook, Slack triage or a GitHub event." },
			{ title: "Get the result", body: "Every run is kept with its output, and you're notified when it's done." },
		],
		faq: [
			{
				q: "Do automations run when my computer is off?",
				a: "Yes, on Zuse Cloud. Local automations run while the app is open on your machine.",
			},
			{
				q: "Can I run one by hand?",
				a: "Yes. Every automation has a Run now button, and runs can be started from the CLI too.",
			},
		],
		related: ["use-cases/bug-fixing", "use-cases/maintenance", "product/plugins"],
	},
	{
		slug: "interns",
		name: "Interns",
		blurb: "Split a big goal across your agents.",
		icon: "bolt",
		seoTitle: "Interns: orchestrate many coding agents",
		seoDescription:
			"Interns split a goal into threads across your coding agents, keep them moving and ask you only when they need a decision.",
		title: "One goal in, many pull requests out.",
		body: "An Intern takes a big goal, splits it into threads, hands each one to an agent and keeps them moving. It only asks you when it needs a decision.",
		art: "interns",
		steps: [
			{ title: "Give it a goal", body: "A roadmap item, a migration, or a list of issues." },
			{ title: "It plans the threads", body: "Each thread goes to the agent best suited for it." },
			{ title: "Answer when asked", body: "Threads that need you show up in one place. The rest keep going." },
		],
		faq: [
			{
				q: "How is an Intern different from an automation?",
				a: "An automation runs one saved task. An Intern plans and runs many threads toward one goal.",
			},
		],
		related: ["use-cases/migrations", "product/parallel-agents", "product/automations"],
	},
	{
		slug: "mobile",
		name: "iOS and Android",
		blurb: "Follow every run from your phone.",
		icon: "phone",
		seoTitle: "Zuse for iPhone and Android",
		seoDescription:
			"Follow every coding agent run from your phone. Get notified when it's ready, approve what needs you and merge from anywhere.",
		title: "Your agents, in your pocket.",
		body: "Follow every run from your phone. Get a notification when it's ready, answer when an agent asks, and merge the pull request from wherever you are.",
		art: "phones",
		steps: [
			{ title: "Pair your phone", body: "Scan a code from the desktop app, or sign in for cloud chats." },
			{ title: "Start or follow a chat", body: "The same chats as your desktop, live." },
			{ title: "Approve and merge", body: "Answer permission requests and merge without opening a laptop." },
		],
		faq: [
			{ q: "Is the mobile app free?", a: "Yes. It works with the free desktop app and with Zuse Cloud." },
		],
		related: ["use-cases/ship-from-anywhere", "product/cloud", "product/automations"],
	},
	{
		slug: "teams",
		name: "Teams",
		blurb: "Shared chats, setup and minutes.",
		icon: "team",
		soon: true,
		seoTitle: "Zuse for teams",
		seoDescription:
			"Team workspaces for coding agents: roles, shared chats, one pool of cloud minutes, and shared setup, secrets and plugins.",
		title: "Your whole team, one workspace.",
		body: "Invite your team to a shared workspace. Share chats when you want a second pair of eyes, set up the cloud computer once, and draw from one pool of minutes.",
		art: "team",
		steps: [
			{ title: "Create a workspace", body: "From the workspace switcher. Invite people by email." },
			{ title: "Set it up once", body: "Machine setup, secrets, plugins and instructions, shared with everyone." },
			{ title: "Work together", body: "Share a chat as view or edit. Every message runs as the person who sent it." },
		],
		faq: [
			{ q: "Is there a per-seat charge?", a: "No. Standard plans share one pool of minutes with no seat charge." },
		],
		related: ["product/cloud", "product/automations", "use-cases/code-review"],
	},
	{
		slug: "review",
		name: "Review and merge",
		blurb: "Every diff checked before it ships.",
		icon: "review",
		seoTitle: "Review agent pull requests in one place",
		seoDescription:
			"See every changed file, choose what goes in the commit, push and open the pull request. Zuse Review posts findings to GitHub.",
		title: "Every change checked before it ships.",
		body: "See every changed file and diff, choose what goes into the commit, push and open the pull request from one place. Zuse Review reads the change and posts findings to GitHub.",
		art: "review",
		steps: [
			{ title: "Read the diff", body: "File by file, with the agent's summary next to it." },
			{ title: "Run a review", body: "Zuse Review checks the change with your own Codex or Claude plan." },
			{ title: "Fix and merge", body: "Send findings back to the agent, then merge when checks pass." },
		],
		faq: [
			{ q: "Does the review use my tokens?", a: "Yes. Reviews run on your device with your Codex or Claude plan." },
		],
		related: ["use-cases/code-review", "product/handoff", "product/parallel-agents"],
	},
	{
		slug: "handoff",
		name: "Hand off between agents",
		blurb: "Switch agents without losing the plan.",
		icon: "handoff",
		seoTitle: "Switch coding agents mid-task",
		seoDescription:
			"Hit a usage limit or want a second opinion? Continue in another coding agent with the plan, transcript and changed files attached.",
		title: "Switch agents mid-task, keep the context.",
		body: "Hit a usage limit or want a second opinion? Continue in another agent with the plan, the transcript and the changed files already attached.",
		art: "handoff",
		steps: [
			{ title: "Pick another agent", body: "From the same chat, in one click." },
			{ title: "Context comes along", body: "The plan, the transcript and the changed files." },
			{ title: "Keep going", body: "The new agent picks up where the last one stopped." },
		],
		faq: [],
		related: ["product/parallel-agents", "product/review", "use-cases/code-review"],
	},
	{
		slug: "plugins",
		name: "Plugins",
		blurb: "Slack, Linear, GitHub, Sentry and more.",
		icon: "plug",
		seoTitle: "Plugins for coding agents",
		seoDescription:
			"Connect Slack, Linear, GitHub, GitLab, Notion, Sentry and more. Agents read the ticket, the thread and the error before they start.",
		title: "Agents that read the ticket first.",
		body: "Connect Slack, Linear, GitHub, GitLab, Notion, Sentry and more. Agents read the ticket, the thread and the error before they start, and report back where the work came from.",
		art: "plugins",
		steps: [
			{ title: "Connect a tool", body: "Sign in once. Zuse never asks for passwords in chat." },
			{ title: "Mention it in a task", body: "Link an issue, a thread or an error." },
			{ title: "Get updates there", body: "Results go back to the issue or the thread." },
		],
		faq: [],
		related: ["product/automations", "use-cases/bug-fixing", "product/cloud"],
	},
	{
		slug: "computer-use",
		name: "Computer use",
		blurb: "Agents that click through your apps.",
		icon: "cursor",
		soon: true,
		seoTitle: "Computer use for coding agents",
		seoDescription:
			"Let your coding agent use your Mac's apps to test its work, with a live preview, approvals, and access that switches off when the turn ends.",
		title: "Agents that click through your apps.",
		body: "Turn on computer use for one message or a whole chat and the agent can open apps, click and type to check its own work. You watch it live and can stop it at any time.",
		art: "computer",
		steps: [
			{ title: "Set it up once", body: "Settings checks your Mac's permissions and gets everything ready." },
			{ title: "Allow it in a chat", body: "For the next message only, or for the whole chat." },
			{ title: "Watch it work", body: "A floating preview shows the window it's using." },
		],
		faq: [],
		related: ["product/simulators", "product/review", "use-cases/mobile-qa"],
	},
	{
		slug: "simulators",
		name: "Simulators and phones",
		blurb: "Test apps on iOS and Android devices.",
		icon: "device",
		soon: true,
		seoTitle: "iOS and Android simulators for coding agents",
		seoDescription:
			"Agents install, tap through and screenshot your iOS and Android apps on local simulators or Revyl cloud phones.",
		title: "Agents that test on real devices.",
		body: "Agents open your app on a local simulator or a Revyl cloud phone, tap through it, take screenshots and check their own work before you see it.",
		art: "devices",
		steps: [
			{ title: "Pick a device", body: "Any local simulator, or any iPhone or Android model from Revyl's cloud." },
			{ title: "Install the build", body: "The agent installs your build and launches it." },
			{ title: "Tap through it", body: "It taps, types and screenshots, and shows you what it saw." },
		],
		faq: [],
		related: ["use-cases/mobile-qa", "product/computer-use", "product/cloud"],
	},
];

/* ------------------------------------------------------------------ */
/* Use cases                                                           */
/* ------------------------------------------------------------------ */

export const USE_CASE_GROUPS: { label: string; slugs: string[] }[] = [
	{ label: "By task", slugs: ["bug-fixing", "code-review", "migrations", "maintenance"] },
	{ label: "By workflow", slugs: ["mobile-qa", "ship-from-anywhere"] },
];

export const USE_CASE_PAGES: Page[] = [
	{
		slug: "bug-fixing",
		name: "Bug fixing",
		blurb: "From a Sentry error to a pull request.",
		icon: "bug",
		seoTitle: "Fix bugs with coding agents",
		seoDescription:
			"Turn Sentry errors and Linear issues into pull requests. Zuse reads the error, reproduces it and opens a fix for review.",
		title: "From an error to a fix, while you sleep.",
		body: "Point Zuse at a Sentry error or a Linear issue. An agent reads the stack trace, finds the cause, writes the fix with a test, and opens a pull request for you to review.",
		art: "automations",
		steps: [
			{ title: "An error comes in", body: "From Sentry, a Linear issue or a Slack message." },
			{ title: "An agent picks it up", body: "On its own branch, with the error and the ticket attached." },
			{ title: "A fix waits for you", body: "A pull request with a test and a summary of the cause." },
		],
		faq: [],
		related: ["product/automations", "product/plugins", "product/cloud"],
	},
	{
		slug: "code-review",
		name: "Code review",
		blurb: "Every pull request reviewed and fixed.",
		icon: "review",
		seoTitle: "Automated code review with coding agents",
		seoDescription:
			"Review every pull request with Zuse Review, then send comments and failing checks back to an agent to fix.",
		title: "Every pull request, reviewed and fixed.",
		body: "Run Zuse Review on any pull request with your own Codex or Claude plan. Findings land on the right lines in GitHub, and an agent can fix them before a person looks.",
		art: "review",
		steps: [
			{ title: "Open the pull request", body: "Yours, a teammate's, or one an agent wrote." },
			{ title: "Review it", body: "Findings with severity, file and lines, posted to GitHub." },
			{ title: "Fix it", body: "Send findings and red checks back to the agent." },
		],
		faq: [],
		related: ["product/review", "product/handoff", "product/teams"],
	},
	{
		slug: "migrations",
		name: "Migrations",
		blurb: "Big refactors split across agents.",
		icon: "layers",
		seoTitle: "Run large code migrations with coding agents",
		seoDescription:
			"Split a framework upgrade or a large refactor into threads, run them in parallel, and review one pull request at a time.",
		title: "Big migrations, in small pull requests.",
		body: "Give an Intern the migration. It splits the work by package or folder, runs each part on its own agent and worktree, and hands you pull requests small enough to review.",
		art: "interns",
		steps: [
			{ title: "Describe the migration", body: "The upgrade, the rules, and what done looks like." },
			{ title: "It's split into threads", body: "One per package, folder or route, each on its own branch." },
			{ title: "Review piece by piece", body: "Merge each pull request when its checks pass." },
		],
		faq: [],
		related: ["product/interns", "product/parallel-agents", "product/cloud"],
	},
	{
		slug: "maintenance",
		name: "Repo maintenance",
		blurb: "Upgrades and flaky tests on a schedule.",
		icon: "wrench",
		seoTitle: "Automate repo maintenance with coding agents",
		seoDescription:
			"Dependency upgrades, flaky tests, lint fixes and docs, done by agents on a schedule and opened as pull requests.",
		title: "The chores get done on their own.",
		body: "Dependency upgrades, flaky tests, lint warnings and stale docs. Put them on a schedule and review the pull requests with your morning coffee.",
		art: "automations",
		steps: [
			{ title: "Save the chore", body: "Write it once as an automation." },
			{ title: "Pick a schedule", body: "Every weekday, every Monday, or every hour." },
			{ title: "Review the result", body: "A pull request, or a note that nothing needed doing." },
		],
		faq: [],
		related: ["product/automations", "product/cloud", "use-cases/bug-fixing"],
	},
	{
		slug: "mobile-qa",
		name: "Mobile app QA",
		blurb: "Agents that tap through your app.",
		icon: "device",
		soon: true,
		seoTitle: "Mobile app QA with coding agents",
		seoDescription:
			"Agents build your iOS or Android app, install it on a simulator or cloud phone, tap through the change and attach screenshots.",
		title: "Agents that test the app, not just the code.",
		body: "After a change, the agent installs your build on a simulator or a Revyl cloud phone, taps through the screen it changed, and attaches screenshots to the chat.",
		art: "devices",
		steps: [
			{ title: "Make the change", body: "Any agent, in its own worktree." },
			{ title: "Install and tap", body: "On a local simulator or a cloud iPhone or Android." },
			{ title: "See the screenshots", body: "Before you open the pull request." },
		],
		faq: [],
		related: ["product/simulators", "product/computer-use", "product/mobile"],
	},
	{
		slug: "ship-from-anywhere",
		name: "Ship from anywhere",
		blurb: "Laptop to cloud to phone, one chat.",
		icon: "spark",
		seoTitle: "Ship code from anywhere with coding agents",
		seoDescription:
			"Start a task on your laptop, move it to Zuse Cloud, and approve and merge from your phone.",
		title: "Start at your desk, merge from the train.",
		body: "Start a task on your laptop and move it to Zuse Cloud when you leave. Follow along on your phone, answer when an agent asks, and merge when it's ready.",
		art: "phones",
		steps: [
			{ title: "Start on your laptop", body: "Any agent, any repo." },
			{ title: "Move it to the cloud", body: "The chat and its changes move to a cloud computer." },
			{ title: "Finish on your phone", body: "Approve, comment and merge from iPhone or Android." },
		],
		faq: [],
		related: ["product/mobile", "product/cloud", "product/automations"],
	},
];

export const SECTIONS: Record<Section, { label: string; pages: Page[]; groups: { label: string; slugs: string[] }[] }> = {
	product: { label: "Product", pages: PRODUCT_PAGES, groups: PRODUCT_GROUPS },
	"use-cases": { label: "Use cases", pages: USE_CASE_PAGES, groups: USE_CASE_GROUPS },
};

export const pagePath = (section: Section, slug: string) => `/${section}/${slug}`;

/** "product/cloud" -> the page and its section. */
export function resolvePage(ref: string): { section: Section; page: Page } | undefined {
	const [section, slug] = ref.split("/") as [Section, string];
	const page = SECTIONS[section]?.pages.find((p) => p.slug === slug);
	return page ? { section, page } : undefined;
}

/** Every page path, for the sitemap. */
export const ALL_PAGE_PATHS = (Object.keys(SECTIONS) as Section[]).flatMap((section) =>
	SECTIONS[section].pages.map((page) => pagePath(section, page.slug)),
);

// Sample data for the landing page's desktop demo. Thread conversations and
// replies are illustrative English content, like a product screenshot; the
// interface around them is translated.
import type { DesktopIconName } from "./desktop-icons";

export type Provider = "codex" | "claude" | "gemini" | "opencode";
export type Environment = "local" | "cloud";

export const PROVIDERS: Record<
	Provider,
	{ label: string; icon: DesktopIconName; color?: string }
> = {
	codex: { label: "Codex", icon: "codex" },
	claude: { label: "Claude Code", icon: "claude", color: "#d97757" },
	gemini: { label: "Gemini", icon: "gemini", color: "#6f9cf5" },
	opencode: { label: "OpenCode", icon: "opencode" },
};

export const PROVIDER_ORDER = Object.keys(PROVIDERS) as Provider[];

export type DemoModel = {
	id: string;
	provider: Provider;
	label: string;
	fast?: boolean;
};

export const MODELS: DemoModel[] = [
	{ id: "gpt-5.4", provider: "codex", label: "GPT-5.4" },
	{ id: "gpt-5.3-codex", provider: "codex", label: "GPT-5.3 Codex" },
	{ id: "gpt-5.2", provider: "codex", label: "GPT-5.2" },
	{
		id: "gpt-5.1-codex-mini",
		provider: "codex",
		label: "GPT-5.1 Codex Mini",
		fast: true,
	},
	{ id: "opus", provider: "claude", label: "Opus" },
	{ id: "sonnet", provider: "claude", label: "Sonnet" },
	{ id: "haiku", provider: "claude", label: "Haiku", fast: true },
	{ id: "gemini-3-pro", provider: "gemini", label: "Gemini 3 Pro" },
	{ id: "gemini-3-flash", provider: "gemini", label: "Gemini 3 Flash", fast: true },
	{ id: "glm-4.6", provider: "opencode", label: "GLM-4.6" },
	{ id: "qwen3-coder", provider: "opencode", label: "Qwen3 Coder" },
];

export const DEFAULT_MODEL_ID = "gpt-5.4";
export const DEFAULT_FAVORITES = ["gpt-5.3-codex", "opus"];
export const REASONING_LEVELS = ["low", "medium", "high", "extra_high"] as const;
export type Reasoning = (typeof REASONING_LEVELS)[number];

export const PROJECTS = [
	"zuse",
	"forkzero",
	"server",
	"mobile",
	"marketing-site",
	"desktop",
	"docs",
] as const;

export type StepKind = "commands" | "read" | "edit" | "search";
export type Step = { kind: StepKind; count: number; detail: string };

export type Turn =
	| { role: "user"; text: string }
	| {
			role: "assistant";
			seconds: number;
			steps: Step[];
			text: string[];
			diff?: { files: number; additions: number; deletions: number };
			/** Still running: steps stream in and the text is withheld. */
			pending?: boolean;
			/** When a running reply started (ms), for its live timer. */
			startedAt?: number;
	  };

export type DemoThread = {
	id: string;
	/** A message key for seeded threads, or the literal title of a new one. */
	title: string;
	titleKey?: string;
	project: string | null;
	branch: string;
	environment: Environment;
	provider: Provider;
	pr?: number;
	status: "working" | "done" | { time: string };
	pinned?: boolean;
	turns: Turn[];
};

export const SEED_THREADS: DemoThread[] = [
	{
		id: "polish-landing",
		title: "Polish the chat landing",
		titleKey: "demo:polish_the_chat_landing",
		project: "zuse",
		branch: "zuse/polish-chat-landing",
		environment: "local",
		provider: "codex",
		pr: 248,
		status: { time: "17m" },
		pinned: true,
		turns: [
			{
				role: "user",
				text: "The empty chat screen feels flat. Give it the arcade band from the desktop and tighten the heading spacing.",
			},
			{
				role: "assistant",
				seconds: 94,
				steps: [
					{ kind: "search", count: 2, detail: "new-thread background, arcade" },
					{ kind: "read", count: 4, detail: "shell.rs, arcade.rs, hero.tsx, theme.rs" },
					{ kind: "edit", count: 3, detail: "hero.tsx, arcade.ts, landing.css" },
					{ kind: "commands", count: 2, detail: "bun run lint, bun run test" },
				],
				text: [
					"The landing now draws the same invaders band as the desktop: three dithered rows that fade toward the heading, with a ship sliding underneath. It pauses off screen and holds still under reduced motion.",
					"I moved the heading up 8px and put “Start without a project” right under it, so the pair reads as one group above the composer. Lint and all 203 tests pass.",
				],
				diff: { files: 3, additions: 151, deletions: 9 },
			},
		],
	},
	{
		id: "cloud-environments",
		title: "Implement cloud environments",
		titleKey: "demo:implement_cloud_environments",
		project: "forkzero",
		branch: "forkzero/cloud-environments",
		environment: "cloud",
		provider: "claude",
		pr: 244,
		status: { time: "34m" },
		pinned: true,
		turns: [
			{
				role: "user",
				text: "Let a project define its cloud environment: install command, env vars and ports. New cloud threads should start ready.",
			},
			{
				role: "assistant",
				seconds: 312,
				steps: [
					{ kind: "read", count: 7, detail: "config loader, runtime, routes" },
					{ kind: "edit", count: 6, detail: "environment.rs, routes.rs, migrations" },
					{ kind: "commands", count: 4, detail: "cargo test -p cloud" },
				],
				text: [
					"Projects can now ship a `cloud.toml` with `install`, `env` and `ports`. The runtime runs the install step once per image and caches it, so a new cloud thread boots in about 6 seconds instead of 70.",
					"Secrets stay out of the file: `env` entries can reference the project's encrypted variables. I added a migration for the new table and tests for missing and malformed files.",
				],
				diff: { files: 6, additions: 79, deletions: 1 },
			},
		],
	},
	{
		id: "composer-focus",
		title: "Fix composer focus",
		titleKey: "demo:fix_composer_focus",
		project: "forkzero",
		branch: "forkzero/fix-composer-focus",
		environment: "local",
		provider: "codex",
		status: "working",
		turns: [
			{
				role: "user",
				text: "After closing the model picker with Escape, typing goes nowhere. Focus should return to the composer.",
			},
			{
				role: "assistant",
				seconds: 43,
				steps: [
					{ kind: "search", count: 3, detail: "close_picker, focus handle" },
					{ kind: "read", count: 2, detail: "pickers.rs, composer.rs" },
				],
				text: [],
				pending: true,
			},
		],
	},
	{
		id: "review-changes",
		title: "Review current changes",
		titleKey: "demo:review_current_changes",
		project: "forkzero",
		branch: "forkzero/review-current-changes",
		environment: "cloud",
		provider: "claude",
		pr: 251,
		status: "done",
		turns: [
			{ role: "user", text: "Review my branch before I open the PR." },
			{
				role: "assistant",
				seconds: 128,
				steps: [
					{ kind: "commands", count: 3, detail: "git diff origin/main, cargo clippy" },
					{ kind: "read", count: 9, detail: "every changed file" },
				],
				text: [
					"Two things to fix before opening the PR:",
					"1. `retry_upload` retries on 4xx responses too, so an expired token loops until the timeout. Retry only on 5xx and network errors.",
					"2. The new settings row has no keyboard focus style. Everything else looks good, and tests pass on this branch.",
				],
			},
		],
	},
	{
		id: "deployment-status",
		title: "Add deployment status",
		titleKey: "demo:add_deployment_status",
		project: "forkzero",
		branch: "forkzero/add-deployment-status",
		environment: "local",
		provider: "gemini",
		status: { time: "51m" },
		turns: [
			{
				role: "user",
				text: "Show the latest deploy status next to each branch in the sidebar.",
			},
			{
				role: "assistant",
				seconds: 76,
				steps: [
					{ kind: "read", count: 3, detail: "sidebar.tsx, deploys.ts, api.ts" },
					{ kind: "edit", count: 2, detail: "sidebar.tsx, deploys.ts" },
					{ kind: "commands", count: 2, detail: "bun test sidebar" },
				],
				text: [
					"Each branch row now shows a small dot: green for live, amber while deploying, red when the last deploy failed. Hovering it shows the time and commit.",
					"Statuses refresh every 30 seconds and only while the window is focused.",
				],
				diff: { files: 2, additions: 64, deletions: 5 },
			},
		],
	},
	{
		id: "project-docs",
		title: "Update project documentation",
		titleKey: "demo:update_project_documentation",
		project: "zuse",
		branch: "zuse/update-project-documentation",
		environment: "cloud",
		provider: "claude",
		status: { time: "1h" },
		turns: [
			{
				role: "user",
				text: "The README still describes the old setup. Bring it up to date.",
			},
			{
				role: "assistant",
				seconds: 58,
				steps: [
					{ kind: "read", count: 5, detail: "README.md, package.json, docs/" },
					{ kind: "edit", count: 2, detail: "README.md, docs/setup.md" },
				],
				text: [
					"Rewrote the setup section around `bun install` and the new dev script, removed the Electron steps, and linked the cloud environments guide.",
				],
				diff: { files: 2, additions: 42, deletions: 37 },
			},
		],
	},
];

/** A short finished chat, so the compact sidebar reads like a real workspace. */
function quick(
	id: string,
	title: string,
	project: string,
	environment: Environment,
	provider: Provider,
	status: DemoThread["status"],
	prompt: string,
	reply: string,
	diff?: { files: number; additions: number; deletions: number },
	pr?: number,
): DemoThread {
	return {
		id,
		title,
		project,
		branch: `${project}/${id}`,
		environment,
		provider,
		pr,
		status,
		turns: [
			{ role: "user", text: prompt },
			{ role: "assistant", seconds: 74, steps: [{ kind: "read", count: 6, detail: "src/" }], text: [reply], diff },
		],
	};
}

SEED_THREADS.push(
	quick("model-picker", "Clean up the model picker", "zuse", "cloud", "claude", { time: "3m" }, "Group the model picker by provider.", "Grouped models by provider and moved fast models to the bottom of each group."),
	quick("seo-automation", "Daily SEO automation", "zuse", "cloud", "codex", { time: "9m" }, "Set up a daily automation that checks our pages for broken meta tags.", "Added the automation. It runs at 8:00 and opens a PR when it finds problems.", { files: 4, additions: 1024, deletions: 234 }, 256),
	quick("rate-limits", "Rate limit headers on the API", "server", "local", "codex", { time: "22m" }, "Return rate limit headers on every API response.", "Added X-RateLimit headers in the middleware with tests for each route group.", { files: 6, additions: 150, deletions: 5 }, 112),
	quick("queue-retries", "Retry failed webhook jobs", "server", "cloud", "gemini", { time: "6h" }, "Failed webhook jobs should retry with backoff.", "Jobs now retry five times with exponential backoff, then move to the dead letter queue."),
	quick("offline-feed", "Offline mode for the feed", "mobile", "local", "claude", { time: "47m" }, "Cache the feed so it works offline.", "The feed now reads from a local cache first and refreshes in the background.", { files: 9, additions: 3700, deletions: 2000 }, 87),
	quick("android-port", "Port the iOS share sheet to Android", "mobile", "cloud", "opencode", { time: "1d" }, "Bring the iOS share sheet to Android.", "Built the Android share sheet with the same options and order as iOS."),
);

/** A short thread title from the first words of a prompt. */
export function titleFromPrompt(prompt: string) {
	const words = prompt.trim().replace(/\s+/g, " ").split(" ");
	const title = words.slice(0, 6).join(" ");
	const clipped = words.length > 6 ? `${title}…` : title;
	return clipped.charAt(0).toUpperCase() + clipped.slice(1);
}

export function branchFromPrompt(project: string | null, prompt: string) {
	const slug =
		prompt
			.toLowerCase()
			.replace(/[^a-z0-9\s-]/g, "")
			.trim()
			.split(/\s+/)
			.slice(0, 4)
			.join("-") || "new-thread";
	return project ? `${project}/${slug}` : slug;
}

/** A believable reply to whatever the visitor typed. */
export function replyTo(
	prompt: string,
	project: string | null,
): Extract<Turn, { role: "assistant" }> {
	const p = prompt.toLowerCase();
	const where = project ?? "this folder";
	// "Can you add tests for the composer?" -> "the composer"
	const testSubject =
		/\btests?\s+(?:for|of|on|to|around)\s+(.+?)[?.!]*$/i.exec(prompt.trim())?.[1] ??
		"the code you changed";

	if (/^(hi|hey|hello|yo|sup|hola)\b/.test(p)) {
		return {
			role: "assistant",
			seconds: 2,
			steps: [],
			text: [
				`Hi! I'm working in ${where}. Ask me to fix a bug, build a feature, write tests or review your changes, and I'll do it on a branch you can check before anything merges.`,
			],
		};
	}
	if (/\btests?\b|\bspecs?\b|\bcoverage\b/.test(p)) {
		return {
			role: "assistant",
			seconds: 71,
			steps: [
				{ kind: "search", count: 2, detail: "untested exports" },
				{ kind: "read", count: 4, detail: "src/session.ts, src/retry.ts" },
				{ kind: "edit", count: 2, detail: "session.test.ts, retry.test.ts" },
				{ kind: "commands", count: 2, detail: "bun test" },
			],
			text: [
				`Added tests for ${testSubject}. They cover the happy path, empty input and the error state.`,
				"All 31 tests pass, and coverage there went from 62% to 94%.",
			],
			diff: { files: 2, additions: 118, deletions: 0 },
		};
	}
	if (/\b(fix|bug|error|crash|broken|fails?|issue)\b/.test(p)) {
		return {
			role: "assistant",
			seconds: 84,
			steps: [
				{ kind: "search", count: 3, detail: "error message, call sites" },
				{ kind: "read", count: 3, detail: "src/handler.ts, src/state.ts" },
				{ kind: "edit", count: 2, detail: "src/handler.ts, handler.test.ts" },
				{ kind: "commands", count: 2, detail: "bun test, bun run lint" },
			],
			text: [
				`Found it. The handler read state before the async load finished, so the first call after a reload saw an empty value. I now await the load and added a regression test so it can't come back.`,
				"Tests and lint pass. The fix is on its own branch, ready for you to review.",
			],
			diff: { files: 2, additions: 23, deletions: 6 },
		};
	}
	if (/\breview|look over|check my\b/.test(p)) {
		return {
			role: "assistant",
			seconds: 96,
			steps: [
				{ kind: "commands", count: 2, detail: "git diff origin/main" },
				{ kind: "read", count: 6, detail: "every changed file" },
			],
			text: [
				"I reviewed the branch. One real issue: the cache key ignores the user id, so two accounts on one machine can see each other's results.",
				"The rest is small: an unused import and a missing loading state. Want me to fix all three?",
			],
		};
	}
	if (/readme|docs?\b|document/.test(p)) {
		return {
			role: "assistant",
			seconds: 48,
			steps: [
				{ kind: "read", count: 4, detail: "README.md, package.json" },
				{ kind: "edit", count: 2, detail: "README.md, docs/setup.md" },
			],
			text: [
				"Updated the docs: a shorter quick start, the current commands, and a troubleshooting section for the two errors people hit most.",
			],
			diff: { files: 2, additions: 56, deletions: 31 },
		};
	}
	return {
		role: "assistant",
		seconds: 67,
		steps: [
			{ kind: "search", count: 2, detail: "related code" },
			{ kind: "read", count: 5, detail: "the files involved" },
			{ kind: "edit", count: 3, detail: "implementation and tests" },
			{ kind: "commands", count: 2, detail: "bun test, bun run lint" },
		],
		text: [
			`Done. I made the change in ${where}, kept it to the files that needed it, and added a test so it stays working.`,
			"Tests and lint pass. Everything is on its own branch, so you can review the diff before it goes anywhere.",
		],
		diff: { files: 3, additions: 87, deletions: 12 },
	};
}

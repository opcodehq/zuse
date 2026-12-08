import type { ProductId } from "@/components/site/product-menu";

/** The copy for each /product/<id> page. English only for now. */
export interface ProductPage {
	id: ProductId;
	eyebrow: string;
	title: string;
	lede: string;
	seoTitle: string;
	seoDescription: string;
	keywords: string[];
	/** Heading above the feature grid. */
	featuresTitle: string;
	/** Each feature's icon is a stroke path on a 24-unit grid. */
	features: { title: string; body: string; icon: string }[];
	steps: { title: string; body: string }[];
	beta?: boolean;
}

export const PRODUCT_PAGES: Record<ProductId, ProductPage> = {
	desktop: {
		id: "desktop",
		eyebrow: "Desktop app",
		title: "Every agent, side by side.",
		lede: "Run Claude Code, Codex and more in parallel on macOS, Windows and Linux. Each thread gets its own worktree, so agents never step on each other.",
		seoTitle: "Zuse Desktop: run coding agents in parallel",
		seoDescription:
			"The Zuse desktop app runs Claude Code, Codex and other coding agents side by side, each in its own worktree, with a review view for every change.",
		keywords: ["Zuse desktop", "parallel coding agents", "Claude Code GUI", "Codex desktop", "git worktrees"],
		featuresTitle: "Built for running agents in parallel.",
		features: [
			{ title: "One window, many agents", body: "Start a thread with any agent you already pay for and keep several running at once.", icon: "M3 4h7v7H3zM14 4h7v7h-7zM3 15h7v5H3zM14 15h7v5h-7z" },
			{ title: "Isolated worktrees", body: "Every thread works on its own branch and checkout. Your main tree stays clean.", icon: "M6 3v12M18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM18 9a9 9 0 0 1-9 9" },
			{ title: "Review built in", body: "Read the diff, leave comments for the agent, and commit or open a pull request from the same place.", icon: "M9 11l3 3 8-8M20 12v6a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h9" },
			{ title: "Your keys, your plans", body: "Zuse uses the agents and subscriptions you already have. No markup on tokens.", icon: "M7.5 15.5a4 4 0 1 1 5.66-5.66 4 4 0 0 1-5.66 5.66ZM13.2 9.8 21 2M18 5l3 3M15.5 7.5l2.5 2.5" },
		],
		steps: [
			{ title: "Open a repo", body: "Point Zuse at any local repository." },
			{ title: "Start threads", body: "Pick an agent per task and let them run in parallel." },
			{ title: "Review and ship", body: "Check each diff, then merge what's ready." },
		],
	},
	zappers: {
		id: "zappers",
		eyebrow: "Zappers",
		title: "One goal in, finished work out.",
		lede: "Zappers are orchestrators. Give one a goal and it splits the work into threads across your agents, keeps them moving and only pings you when it needs a decision.",
		seoTitle: "Zappers: orchestrate coding agents toward one goal",
		seoDescription:
			"Zappers split a goal into threads across Claude Code, Codex and other agents, track their progress and bring the results back for review.",
		keywords: ["Zuse Zappers", "agent orchestration", "multi-agent coding", "parallel agents"],
		featuresTitle: "A lead engineer for your agents.",
		features: [
			{ title: "Plans the work", body: "A Zapper breaks a goal into focused threads and picks the right agent for each.", icon: "M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01" },
			{ title: "Runs it in parallel", body: "Threads run side by side in their own worktrees or cloud computers.", icon: "M12 2 2 7l10 5 10-5-10-5ZM2 17l10 5 10-5M2 12l10 5 10-5" },
			{ title: "Asks when it matters", body: "You hear from it for approvals and open questions, not every step.", icon: "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2zM12 7v4M12 14h.01" },
			{ title: "Merges together", body: "Review every pull request it produced and merge them as one change.", icon: "M18 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM6 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM6 21V9a9 9 0 0 0 9 9" },
		],
		steps: [
			{ title: "Give it a goal", body: "Describe the outcome, or point it at a roadmap or a Linear project." },
			{ title: "Approve the plan", body: "Check the threads it proposes and which agent takes each one." },
			{ title: "Merge the result", body: "Review each pull request and ship them together." },
		],
	},
	plugins: {
		id: "plugins",
		eyebrow: "Plugins & Skills",
		title: "Your tools, wired into every agent.",
		lede: "Connect Slack, Linear, GitHub, Notion, Sentry and more once. Add skills that teach agents how your team works, and every thread can use them.",
		seoTitle: "Zuse Plugins & Skills: connect agents to your tools",
		seoDescription:
			"Connect Slack, Linear, GitHub, Notion, Sentry and more to your coding agents, and share skills that teach them your team's playbooks.",
		keywords: ["Zuse plugins", "agent skills", "MCP integrations", "Linear coding agent", "Slack coding agent"],
		featuresTitle: "Every tool your team already uses.",
		features: [
			{ title: "Connect once", body: "Sign in to a service one time and every agent in every thread can use it.", icon: "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71" },
			{ title: "Skills for your playbooks", body: "Package how you review, release or triage as a skill and share it with the team.", icon: "M4 19.5A2.5 2.5 0 0 1 6.5 17H20V2H6.5A2.5 2.5 0 0 0 4 4.5v15ZM4 19.5A2.5 2.5 0 0 0 6.5 22H20v-5" },
			{ title: "Credentials stay safe", body: "Agents call tools through Zuse without ever seeing your tokens.", icon: "M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10ZM9 12l2 2 4-4" },
			{ title: "Bring your own", body: "Add any MCP server or marketplace alongside the built-in plugins.", icon: "M12 8v8M8 12h8M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Z" },
		],
		steps: [
			{ title: "Pick a plugin", body: "Choose from Slack, Linear, GitHub, Notion, Sentry and more." },
			{ title: "Sign in once", body: "Zuse keeps the credentials and hands agents only what they need." },
			{ title: "Use it anywhere", body: "Every agent in every thread can call it from then on." },
		],
	},
	automations: {
		id: "automations",
		eyebrow: "Automations",
		title: "Agents that start themselves.",
		lede: "Run an agent on a schedule, a webhook or a new issue. Zuse sets up the workspace, does the work and reports back with a summary or a pull request.",
		seoTitle: "Zuse Automations: scheduled and event-driven coding agents",
		seoDescription:
			"Run coding agents on a schedule, a webhook, a new Linear issue or a GitHub event. Zuse prepares the workspace and reports back.",
		keywords: ["Zuse automations", "scheduled coding agent", "agent cron", "webhook coding agent"],
		featuresTitle: "Set it once. It keeps running.",
		features: [
			{ title: "Schedules", body: "Every weekday at nine, every hour, or once next Tuesday.", icon: "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20ZM12 6v6l4 2" },
			{ title: "Events", body: "A new issue, a failing check, a Slack message or any webhook.", icon: "M13 2 4 14h7l-1 8 9-12h-7l1-8Z" },
			{ title: "Ready workspaces", body: "Each run starts from a fresh, configured checkout, locally or in the cloud.", icon: "M3 6a2 2 0 0 1 2-2h4l2 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z" },
			{ title: "A clear log", body: "See what every run did, what it changed and what it needs from you.", icon: "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6M8 13h8M8 17h6" },
		],
		steps: [
			{ title: "Choose a trigger", body: "A schedule, a webhook, a new issue or a failing check." },
			{ title: "Write the task", body: "Tell the agent what to do, in plain words, once." },
			{ title: "Read the report", body: "Every run ends with a summary or a pull request." },
		],
	},
	mobile: {
		id: "mobile",
		eyebrow: "iOS and Android",
		title: "Your agents, in your pocket.",
		lede: "Follow every thread from your phone. Approve a command, answer a question or merge a pull request without opening your laptop.",
		seoTitle: "Zuse for iOS and Android: manage coding agents from your phone",
		seoDescription:
			"The Zuse apps for iPhone and Android let you follow coding agents, approve their actions and merge their work from anywhere.",
		keywords: ["Zuse iOS", "Zuse Android", "coding agent mobile app", "Claude Code on iPhone"],
		featuresTitle: "The whole thread, on a small screen.",
		features: [
			{ title: "Live threads", body: "Watch agents work in real time, on your desktop or in the cloud.", icon: "M22 12h-4l-3 9L9 3l-3 9H2" },
			{ title: "Approvals on the go", body: "Allow a command or a migration with one tap from a notification.", icon: "M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9M10.3 21a1.94 1.94 0 0 0 3.4 0" },
			{ title: "Start from anywhere", body: "Kick off a new task from the train and review it when you're back.", icon: "M22 2 11 13M22 2l-7 20-4-9-9-4 20-7Z" },
			{ title: "Native on both", body: "Built for iOS and Android, with dark mode and notifications.", icon: "M7 2h10a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2ZM10.5 18.5h3" },
		],
		steps: [
			{ title: "Install the app", body: "Get Zuse from the App Store or Google Play." },
			{ title: "Pair your computer", body: "Scan a code from the desktop app to connect." },
			{ title: "Follow along", body: "Get a notification when an agent needs you or finishes." },
		],
	},
	cloud: {
		id: "cloud",
		eyebrow: "Zuse Cloud",
		title: "Delegate from anywhere. Ship from everywhere.",
		lede: "Tag @zuse in Slack, Linear or GitHub. Your coding agents take it from there, running in the cloud and delivering changes ready for review, even when your laptop is closed.",
		seoTitle: "Zuse Cloud: coding agents on their own cloud computers",
		seoDescription:
			"Tag @zuse in Slack, Linear or GitHub and a coding agent picks up the task on its own cloud computer, then returns a pull request for review.",
		keywords: ["Zuse Cloud", "cloud coding agents", "background agents", "tag @zuse"],
		beta: true,
		featuresTitle: "Hand it off and close the laptop.",
		features: [
			{ title: "Tag @zuse", body: "Assign work where it already lives: a Slack thread, a Linear issue or a GitHub comment.", icon: "M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-3.92 7.94" },
			{ title: "A computer per task", body: "Every task runs on its own fresh Linux machine with your setup applied.", icon: "M4 3h16v7H4zM4 14h16v7H4zM8 6.5h.01M8 17.5h.01" },
			{ title: "Pull requests back", body: "Get a summary and passing checks. Merge, comment or send it back.", icon: "M6 3v12M6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM18 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM18 15V9a3 3 0 0 0-3-3h-4M13 3l-3 3 3 3" },
			{ title: "Laptop closed", body: "Work continues in the cloud and you can follow along from your phone.", icon: "M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8Z" },
		],
		steps: [
			{ title: "Tag @zuse", body: "Mention it in Slack, Linear or GitHub with the task." },
			{ title: "It spins up a computer", body: "A fresh Linux machine with your repo and setup applied." },
			{ title: "Review the pull request", body: "Merge it, comment on it or send it back." },
		],
	},
};

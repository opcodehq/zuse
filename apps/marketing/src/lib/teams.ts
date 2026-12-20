import type { Story } from "@/lib/pages";

export const TEAM_SETUP_URL = "https://cal.com/swaraj-zuse";

/**
 * One task from a Slack mention to a merge-ready change, as two pictures.
 * Cloud Interns are private to their creator, so an Intern the whole team
 * shares stays in TEAM_ROLLOUT.next until sharing ships.
 */
export const TEAM_STORIES: Story[] = [
	{
		title: "Ask where the work comes up.",
		body: "Tag @Zuse in a Slack channel with the task. It starts a cloud chat on your repository and replies in the same thread.",
		scene: {
			kind: "thread",
			title: "#checkout",
			people: ["Maya", "Jun"],
			messages: [
				{ who: "Jun", time: "10:02", text: "Customers see a blank page when a coupon has expired." },
				{ who: "Maya", time: "10:04", text: "@Zuse fix the expired coupon crash and add a test." },
				{ who: "Zuse", time: "10:19", text: "Fixed, with a test for expired codes. The changes are ready to review.", tone: "ok" },
			],
		},
	},
	{
		title: "It works on its own computer.",
		body: "Each task gets an isolated cloud computer and the coding agent you chose. Close your laptop and it keeps going.",
		scene: {
			kind: "list",
			title: "Running now",
			rows: [
				{ label: "Fix expired coupon crash", detail: "Claude Code", value: "Ready", tone: "ok", brand: "claude" },
				{ label: "Speed up the search page", detail: "Codex", value: "Running", tone: "work", brand: "codex" },
			],
		},
	},
];

/** What a team can use now in the preview release, and what is still being built. Keep both lists true. */
export const TEAM_ROLLOUT = {
	now: [
		"Tag @Zuse in Slack to start a cloud task, and get the answer in the thread",
		"Run each task with your own connected agent account",
		"Share a chat so a teammate can review it or continue it",
		"One pool of machine minutes, with a cap for each member",
	],
	next: [
		"One Intern the whole team can message in its Slack channel",
		"A shared view of its plan, its tasks and the questions it needs answered",
	],
};

export const TEAM_FEATURES = [
	{
		title: "Pick up where a teammate left off.",
		body: "Keep cloud chats in your team workspace. Read the context, review the work, and continue the conversation without asking for a transcript.",
		label: "Shared conversations",
	},
	{
		title: "Set up once. Build together.",
		body: "Share plugins, skills, settings, and automations so teammates start with the same tools and working agreements.",
		label: "Shared setup",
	},
	{
		title: "Give people the access they need.",
		body: "Invite teammates and manage workspace roles. Keep team work separate from your personal workspace.",
		label: "Workspace roles",
	},
	{
		title: "Keep cloud spending in view.",
		body: "Pool machine minutes in one workspace, set member minute caps, and manage the team's cloud bill together.",
		label: "One pool of minutes",
	},
];

export const TEAM_FAQ = [
	{
		id: "slack",
		question: "How does Zuse work in Slack?",
		answer:
			"An owner or admin connects your Slack workspace, then each teammate connects their own Slack user. Mention @Zuse with a task and it starts a cloud chat and replies in the thread. The task belongs to the person who asked and uses the agent account they connected. Questions and approvals that need a person are answered in Zuse. Slack tasks are in the preview release for now. An Intern that the whole team can message is in early access.",
		href: "https://docs.zuse.sh/how-to/slack-start-task",
		linkLabel: "Set up Slack",
	},
	{
		id: "execution",
		question: "Where does our code run?",
		answer:
			"Local chats run on your own computer. Cloud chats run on isolated cloud computers with the repository and tools needed for the task. Choose where to run each task based on your team's code and data policies.",
		href: "/security#boundaries",
		linkLabel: "Read about execution boundaries",
	},
	{
		id: "credentials",
		question: "Whose agent account pays for model usage?",
		answer:
			"Bring the agent accounts or subscriptions you connect. Zuse Cloud pays for computers; model usage stays with the connected agent account. Shared machine minutes do not include model tokens or grant additional model subscription seats. Check your agent service's terms before sharing access.",
		href: "https://docs.zuse.sh/how-to/cloud-plans-billing",
		linkLabel: "Understand cloud billing",
	},
	{
		id: "visibility",
		question: "What can Zuse and our teammates access?",
		answer:
			"A cloud task needs its checkout, conversation, and selected credentials on the cloud computer. Shared team chats make their context available to workspace members according to their access. Treat prompts, files, and connected tools as team data; review permissions before adding sensitive material.",
		href: "/security#cloud",
		linkLabel: "Read the cloud security details",
	},
	{
		id: "sharing",
		question: "What does the workspace share?",
		answer:
			"Team workspaces bring together shared cloud chats, plugins, skills, settings, automations, and a pool of cloud machine minutes. Your personal workspace is separate. Local command-based plugin servers stay on the computer where they are configured; they are not copied to your teammates or cloud computers.",
		href: "https://docs.zuse.sh/how-to/local-configure-mcp",
		linkLabel: "See how plugin connections work",
	},
	{
		id: "pricing",
		question: "Do we pay for each teammate?",
		answer:
			"Zuse team cloud billing uses a shared pool of machine minutes, with no per-seat charge. Cloud is $20/month and Cloud Max is $50/month in USD. Compute use grows as more computers run, and connected model accounts have their own costs. Review the workspace plan and allowances during setup.",
		href: "/pricing",
		linkLabel: "See plans and allowances",
	},
	{
		id: "limits",
		question: "How do we control cloud costs?",
		answer:
			"Use member minute caps to manage each person's share of the workspace allowance. Cloud plans also have a pay-as-you-go cap, initially $25 per month. Only awake computer time uses minutes; Standard computers use four machine minutes per awake minute and Large computers use eight.",
		href: "https://docs.zuse.sh/how-to/cloud-plans-billing",
		linkLabel: "Read about minutes and spending caps",
	},
	{
		id: "trial",
		question: "How does the $1 trial work?",
		answer:
			"Eligible accounts can start Cloud at $1 for the first seven days with 8 vCPU-hours. It then renews at $20/month with 160 vCPU-hours (40 hours on Standard or 20 on Large). Cloud Max is $50/month with 400 vCPU-hours (100 hours on Standard or 50 on Large). Both sizes share one allowance, including during the trial. Extra time costs $0.50 per Standard hour or $1 per Large hour. The trial has no pay as you go; check eligibility and the renewal price at checkout.",
		href: "/pricing",
		linkLabel: "Compare the plans",
	},
	{
		id: "source",
		question: "Can we inspect the source and security practices?",
		answer:
			"Yes. Zuse is open source. You can inspect the code and read the published security, privacy, and subprocessor information before connecting a repository. Bring your team's deployment, access, or procurement requirements to the setup call so we can work through them with you.",
		href: "/security",
		linkLabel: "Review security and data practices",
	},
];

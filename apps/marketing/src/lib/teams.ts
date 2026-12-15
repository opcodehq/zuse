export const TEAM_SETUP_URL = "https://cal.com/swaraj/15min";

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

import type { PageStory } from "@/lib/pages";

/**
 * The idea and four moments for each product page, keyed by slug.
 * Scenes are small windows from the product; see Story.astro for the cast.
 */
export const PRODUCT_STORIES: Record<string, PageStory> = {
	"parallel-agents": {
		lead: "One agent at a time means you wait on every task. Run several in the same checkout and they overwrite each other's files. Zuse gives every task its own branch and worktree, so you can start the next one while the last one is still thinking.",
		stories: [
			{
				title: "Start the next task without waiting",
				body: "Each task gets its own branch and worktree, so three agents can work on one repo at the same time.",
				scene: {
					kind: "list",
					title: "acme/web",
					meta: "3 running",
					rows: [
						{ brand: "claude", label: "Fix the login redirect loop", detail: "zuse/fix-login", value: "Working", tone: "work" },
						{ brand: "codex", label: "Move billing to the v2 API", detail: "zuse/billing-v2", value: "Working", tone: "work" },
						{ brand: "gemini", label: "Dark mode tokens", detail: "zuse/dark-tokens", value: "Ready", tone: "ok" },
					],
				},
			},
			{
				title: "No agent touches another's files",
				body: "Worktrees keep every change apart until you decide what to merge.",
				scene: {
					kind: "list",
					title: "Changed files",
					meta: "zuse/billing-v2",
					rows: [
						{ icon: "code", label: "billing/client.ts", value: "+142 −96" },
						{ icon: "code", label: "billing/invoices.ts", value: "+88 −61" },
						{ icon: "code", label: "webhooks/stripe.ts", value: "+31 −12" },
					],
					foot: "main is untouched until you merge.",
				},
			},
			{
				title: "Pick the right agent for each job",
				body: "Use Claude Code for one task and Codex for the next, signed in with plans you already pay for.",
				scene: {
					kind: "thread",
					title: "New task",
					messages: [
						{ who: "Maya", time: "10:02", text: "Codex for the API move, Claude for the UI." },
						{ who: "Codex", time: "10:02", text: "On it. Mapping the 14 call sites first." },
						{ who: "Claude Code", time: "10:03", text: "Starting on the settings screen." },
					],
				},
			},
			{
				title: "Review each one on its own",
				body: "Every task ends in its own diff and its own pull request, small enough to read.",
				scene: {
					kind: "list",
					title: "Ready for review",
					rows: [
						{ brand: "gemini", label: "Dark mode tokens", detail: "#481 · 6 files", value: "Checks pass", tone: "ok" },
						{ brand: "claude", label: "Fix the login redirect loop", detail: "#482 · 3 files", value: "Checks pass", tone: "ok" },
						{ brand: "codex", label: "Move billing to the v2 API", detail: "Tests running", value: "Working", tone: "work" },
					],
				},
			},
		],
	},

	cloud: {
		lead: "Agents run for hours, and a laptop closes, sleeps or loses Wi-Fi. Zuse Cloud gives each task its own Linux computer with your repo and setup, so work carries on without you and the pull request is waiting when you're back.",
		stories: [
			{
				title: "Assign it where the work already is",
				body: "Tag @zuse in Slack or Linear and a cloud computer picks the task up.",
				scene: {
					kind: "thread",
					title: "#eng-web",
					meta: "Slack",
					messages: [
						{ who: "Jun", time: "16:12", text: "@zuse uploads over 10 MB return a 500, can you fix it?" },
						{ who: "Zuse", time: "16:12", text: "Started on a cloud computer with Claude Code." },
						{ who: "Zuse", time: "16:31", text: "Opened #482. Streams the body now, tests pass.", tag: "PR ready", tone: "ok" },
					],
				},
			},
			{
				title: "A fresh computer for every task",
				body: "Your repo is cloned, setup runs and secrets are loaded. Nothing is shared between tasks.",
				scene: {
					kind: "list",
					title: "Cloud computer",
					meta: "fix-uploads",
					rows: [
						{ icon: "branch", label: "Cloned acme/web", value: "Done", tone: "ok" },
						{ icon: "wrench", label: "Ran setup", detail: "pnpm install · db migrate", value: "Done", tone: "ok" },
						{ icon: "agents", label: "Claude Code is working", value: "12 min", tone: "work" },
					],
				},
			},
			{
				title: "Close the laptop, keep going",
				body: "Move a chat from your machine to the cloud mid-task. The changes and transcript come along.",
				scene: {
					kind: "thread",
					title: "Upgrade to React 19",
					meta: "This Mac → Cloud",
					messages: [
						{ who: "Maya", time: "18:40", text: "Heading out. Move this to the cloud." },
						{ who: "Zuse", time: "18:40", text: "Moved with 3 changed files. Still running." },
						{ who: "Codex", time: "19:25", text: "Build and tests pass. Opened #490." },
					],
				},
			},
			{
				title: "See it running before you merge",
				body: "Open a live preview from the agent's computer and click through the change yourself.",
				scene: {
					kind: "list",
					title: "Previews",
					rows: [
						{ icon: "spark", label: "web", detail: "pr-482 · port 3000", value: "Live", tone: "ok" },
						{ icon: "spark", label: "storybook", detail: "pr-482 · port 6006", value: "Live", tone: "ok" },
						{ icon: "clock", label: "api", detail: "Sleeping", value: "Wake", tone: "muted" },
					],
				},
			},
		],
	},

	automations: {
		lead: "A lot of engineering work is the same task on a timer: triage last night's errors, bump dependencies, answer the same Slack question. Save it once as an automation and Zuse runs it on a schedule or an event, then tells you what happened.",
		stories: [
			{
				title: "Every weekday before standup",
				body: "Schedule a task and an agent runs it in a fresh workspace, whether or not you're at your desk.",
				scene: {
					kind: "list",
					title: "Triage overnight errors",
					meta: "Every weekday · 9:00",
					rows: [
						{ icon: "clock", label: "Mon 9:00", detail: "2 issues fixed, 1 needs you", value: "Done", tone: "ok" },
						{ icon: "clock", label: "Tue 9:00", detail: "Nothing new", value: "Done", tone: "ok" },
						{ icon: "clock", label: "Wed 9:00", detail: "Reading 4 new errors", value: "Running", tone: "work" },
					],
				},
			},
			{
				title: "Slack questions become runs",
				body: "Point an automation at a channel. New messages start a run, and the answer goes back to the thread.",
				scene: {
					kind: "thread",
					title: "#support-eng",
					messages: [
						{ who: "Priya", time: "11:20", text: "Customer says CSV export drops the last row." },
						{ who: "Claude Code", time: "11:21", text: "Reproduced it. Off-by-one in the paginator." },
						{ who: "Claude Code", time: "11:34", text: "Fix and test in #503.", tag: "PR ready", tone: "ok" },
					],
				},
			},
			{
				title: "Start runs from your own systems",
				body: "Each automation can have a private webhook, so a deploy, an alert or a script can kick it off.",
				scene: {
					kind: "list",
					title: "Triggers",
					rows: [
						{ icon: "clock", label: "Schedule", detail: "Every weekday at 9:00", value: "On", tone: "ok" },
						{ icon: "code", label: "Webhook", detail: "POST /hooks/…/triage", value: "On", tone: "ok" },
						{ brand: "github", label: "GitHub event", detail: "Issue labeled bug", value: "On", tone: "ok" },
					],
				},
			},
			{
				title: "Every run, kept",
				body: "See what each run did, what it cost and what it changed. Cancel one any time.",
				scene: {
					kind: "list",
					title: "Run history",
					meta: "Dependency upgrades",
					rows: [
						{ label: "Bumped 6 packages", detail: "Opened #511", value: "Done", tone: "ok" },
						{ label: "Nothing to update", detail: "No changes", value: "Done", tone: "muted" },
						{ label: "Vite 7 broke 2 tests", detail: "Fixed, opened #498", value: "Done", tone: "ok" },
					],
				},
			},
		],
	},

	interns: {
		lead: "Big goals don't fit in one chat. You end up splitting the work by hand, babysitting five agents and losing track of who's stuck. An Intern does the splitting and the babysitting, and only pulls you in when a thread needs a decision.",
		stories: [
			{
				title: "One goal, split into threads",
				body: "Give an Intern the goal. It plans the threads and hands each one to an agent.",
				scene: {
					kind: "list",
					title: "Ship the Q4 roadmap",
					meta: "4 threads",
					rows: [
						{ brand: "claude", label: "Search filters by date range", value: "2 PRs", tone: "ok" },
						{ brand: "codex", label: "Offline mode in the iOS app", value: "Working", tone: "work" },
						{ brand: "gemini", label: "Invite teammates in onboarding", value: "Needs you", tone: "wait" },
						{ brand: "opencode", label: "Rate limit headers on the API", value: "Working", tone: "work" },
					],
				},
			},
			{
				title: "It asks instead of guessing",
				body: "When a thread hits a real decision, it waits for you. Everything else keeps moving.",
				scene: {
					kind: "thread",
					title: "Invite teammates in onboarding",
					messages: [
						{ who: "Gemini", time: "14:05", text: "Should invites expire? The spec doesn't say.", tag: "Needs you", tone: "wait" },
						{ who: "Leo", time: "14:20", text: "Yes, after 7 days. Admins can resend." },
						{ who: "Gemini", time: "14:21", text: "Got it. Adding expiry and a resend button." },
					],
				},
			},
			{
				title: "Rules and notes it remembers",
				body: "Give each Intern its own rules, so every thread follows how your team works.",
				scene: {
					kind: "list",
					title: "Intern rules",
					rows: [
						{ icon: "book", label: "One pull request per thread" },
						{ icon: "book", label: "Run pnpm test before opening a PR" },
						{ icon: "book", label: "Ask before changing the database schema" },
					],
				},
			},
			{
				title: "Pull requests, not a pile",
				body: "Each thread ends in a pull request you can review and merge on its own.",
				scene: {
					kind: "list",
					title: "Ship the Q4 roadmap",
					meta: "6 of 9 merged",
					rows: [
						{ label: "Date range filter", detail: "#471", value: "Merged", tone: "ok" },
						{ label: "Saved searches", detail: "#476", value: "Merged", tone: "ok" },
						{ label: "Rate limit headers", detail: "#488", value: "In review", tone: "lit" },
					],
				},
			},
		],
	},

	mobile: {
		lead: "Agents finish at odd times, often right after you've walked away. The Zuse app on iPhone and Android tells you when a run is done or stuck, so you can answer, review and merge from wherever you are.",
		stories: [
			{
				title: "Know the moment it's ready",
				body: "Get a notification when a run finishes or an agent needs you, and nothing else.",
				scene: {
					kind: "list",
					title: "Notifications",
					rows: [
						{ brand: "claude", label: "Fix uploads over 10 MB", detail: "Opened #482", value: "Ready", tone: "ok" },
						{ brand: "codex", label: "Billing v2", detail: "Wants to run a migration", value: "Needs you", tone: "wait" },
					],
				},
			},
			{
				title: "Answer from anywhere",
				body: "Approve a command or answer a question in the same chat you started on your desk.",
				scene: {
					kind: "thread",
					title: "Billing v2",
					meta: "iPhone",
					messages: [
						{ who: "Codex", time: "13:10", text: "Run the invoices migration on staging?", tag: "Needs you", tone: "wait" },
						{ who: "Sam", time: "13:12", text: "Yes, staging only." },
						{ who: "Codex", time: "13:14", text: "Done. 1,204 rows migrated, no errors." },
					],
				},
			},
			{
				title: "Watch it work",
				body: "Follow the live transcript with every command, diff and file.",
				scene: {
					kind: "list",
					title: "Fix uploads over 10 MB",
					meta: "Live",
					rows: [
						{ label: "Read 12 files", value: "Done", tone: "ok" },
						{ label: "Streamed the request body", value: "Done", tone: "ok" },
						{ label: "Running tests", value: "Working", tone: "work" },
					],
				},
			},
			{
				title: "Merge without a laptop",
				body: "Read the summary, check the diff and merge the pull request from your phone.",
				scene: {
					kind: "list",
					title: "#482 Fix uploads over 10 MB",
					rows: [
						{ label: "Tests", value: "Passed", tone: "ok" },
						{ label: "CI", value: "Passed", tone: "ok" },
						{ label: "Squash and merge", value: "Merged", tone: "lit" },
					],
				},
			},
		],
	},

	teams: {
		lead: "When agents run on one person's laptop, the rest of the team can't see the work, help steer it or pick it up. A team workspace puts chats, setup and cloud minutes in one shared place, while each chat stays private until you share it.",
		stories: [
			{
				title: "Share a chat, steer it together",
				body: "Share a chat as view or edit. Teammates can watch, comment and steer while it runs.",
				scene: {
					kind: "thread",
					title: "Fix 500 on large uploads",
					people: ["Maya", "Jun", "Ana"],
					meta: "Shared",
					messages: [
						{ who: "Maya", time: "10:38", text: "Uploads over 10 MB return a 500." },
						{ who: "Claude Code", time: "10:41", text: "Streaming the body now. Tests next." },
						{ who: "Jun", time: "10:44", text: "Cover zero-byte files too.", tag: "Steered", tone: "lit" },
					],
				},
			},
			{
				title: "Pick up where a teammate left off",
				body: "You sign off, the agent keeps working on a cloud computer, and whoever is around next replies.",
				scene: {
					kind: "thread",
					title: "Fix 500 on large uploads",
					meta: "Running · 14h",
					messages: [
						{ who: "Maya", time: "18:42", text: "Signing off. Keep going on the tests." },
						{ who: "Claude Code", time: "02:16", text: "All 214 tests pass. Opened #482." },
						{ who: "Ana", time: "09:03", text: "Morning, I'll take #482 from here." },
					],
				},
			},
			{
				title: "Set it up once for everyone",
				body: "Machine setup, secrets, plugins and instructions live in the workspace, not on someone's laptop.",
				scene: {
					kind: "list",
					title: "Acme workspace",
					meta: "Shared setup",
					rows: [
						{ icon: "wrench", label: "Machine recipe", detail: "Node 22 · Postgres 16", value: "v4", tone: "muted" },
						{ icon: "plug", label: "Plugins", detail: "GitHub, Linear, Sentry", value: "Shared", tone: "ok" },
						{ icon: "code", label: "Secrets", detail: "6 shared, 2 personal", value: "Set", tone: "ok" },
					],
				},
			},
			{
				title: "One pool of minutes",
				body: "Cloud usage is split by who sent each message, with an optional monthly limit per person.",
				scene: {
					kind: "list",
					title: "Minutes this month",
					meta: "No seat charge",
					rows: [
						{ label: "Maya", detail: "Owner", value: "38%" },
						{ label: "Jun", detail: "Developer", value: "24%" },
						{ label: "Ana", detail: "Member · limit 10,000", value: "12%" },
					],
				},
			},
		],
	},

	review: {
		lead: "An agent can write a lot of code quickly, and reading it all becomes the slow part. Zuse puts the diff, a review and the fixes in one place, so you only spend time on the parts that matter.",
		stories: [
			{
				title: "Read the change, not the noise",
				body: "Every changed file with the agent's summary next to it. Pick what goes in the commit.",
				scene: {
					kind: "list",
					title: "Fix the login redirect loop",
					meta: "3 files",
					rows: [
						{ icon: "code", label: "auth/session.ts", value: "+24 −9" },
						{ icon: "code", label: "routes/login.tsx", value: "+11 −4" },
						{ icon: "code", label: "auth/session.test.ts", value: "+38", tone: "ok" },
					],
				},
			},
			{
				title: "A second opinion on every change",
				body: "Zuse Review checks the pull request with your own Codex or Claude plan.",
				scene: {
					kind: "list",
					title: "Zuse Review",
					meta: "#482",
					rows: [
						{ label: "Cookie is set before redirect check", detail: "auth/session.ts:41", value: "High", tone: "wait" },
						{ label: "Missing test for expired tokens", detail: "auth/session.test.ts", value: "Medium", tone: "muted" },
						{ label: "Unused import", detail: "routes/login.tsx:3", value: "Low", tone: "muted" },
					],
				},
			},
			{
				title: "Posted where your team reviews",
				body: "The Zuse GitHub App posts findings on the right lines, so everyone sees them.",
				scene: {
					kind: "thread",
					title: "acme/web #482",
					meta: "GitHub",
					messages: [
						{ who: "Zuse", time: "11:02", text: "1 high, 1 medium finding. See inline comments." },
						{ who: "Leo", time: "11:10", text: "Good catch on the cookie order." },
					],
				},
			},
			{
				title: "Findings go back to the agent",
				body: "Send review comments and red checks back to the agent, then merge when it's green.",
				scene: {
					kind: "thread",
					title: "Fix the login redirect loop",
					messages: [
						{ who: "Leo", time: "11:12", text: "Fix the review findings." },
						{ who: "Claude Code", time: "11:19", text: "Moved the redirect check and added the test." },
						{ who: "Zuse", time: "11:24", text: "Checks pass. Ready to merge.", tag: "Green", tone: "ok" },
					],
				},
			},
		],
	},

	handoff: {
		lead: "Every agent has limits: a plan runs out of messages, a model gets stuck, or you want another opinion. Switching usually means pasting context into a new chat by hand. In Zuse you pick another agent and the plan, transcript and changed files come with it.",
		stories: [
			{
				title: "Out of messages? Keep going",
				body: "Continue in another agent when one plan hits its limit. Nothing is lost.",
				scene: {
					kind: "thread",
					title: "Migrate billing to v2",
					messages: [
						{ who: "Claude Code", time: "15:40", text: "You've reached your usage limit until 18:00.", tag: "Limit", tone: "wait" },
						{ who: "Sam", time: "15:41", text: "Continue in Codex." },
						{ who: "Codex", time: "15:41", text: "Picked up the plan. Starting on step 4 of 6." },
					],
				},
			},
			{
				title: "The context comes along",
				body: "The plan, the transcript and the changed files are attached for the next agent.",
				scene: {
					kind: "list",
					title: "Handing off to Codex",
					rows: [
						{ icon: "book", label: "Plan", detail: "6 steps, 3 done", value: "Attached", tone: "ok" },
						{ icon: "chat", label: "Transcript", detail: "42 messages", value: "Attached", tone: "ok" },
						{ icon: "code", label: "Changed files", detail: "5 files", value: "Attached", tone: "ok" },
					],
				},
			},
			{
				title: "Ask another model to check",
				body: "Have a different agent read the work before you merge it.",
				scene: {
					kind: "thread",
					title: "Second opinion",
					messages: [
						{ who: "Ana", time: "16:02", text: "Gemini, review what Codex changed." },
						{ who: "Gemini", time: "16:04", text: "Refunds skip the new webhook signature check." },
						{ who: "Codex", time: "16:09", text: "Fixed and covered with a test." },
					],
				},
			},
			{
				title: "Same branch, same files",
				body: "The next agent works in the same worktree, so there's nothing to merge between them.",
				scene: {
					kind: "list",
					title: "zuse/billing-v2",
					rows: [
						{ brand: "claude", label: "Steps 1 to 3", value: "Done", tone: "ok" },
						{ brand: "codex", label: "Steps 4 to 6", value: "Working", tone: "work" },
					],
				},
			},
		],
	},

	plugins: {
		lead: "The information an agent needs is spread across tools: the bug is in Linear, the discussion is in Slack, the stack trace is in Sentry. Plugins let agents read all of it before they start and report back in the same place.",
		stories: [
			{
				title: "Tag @zuse on the issue",
				body: "Assign work from a Linear issue or a Slack thread. The agent reads it first.",
				scene: {
					kind: "thread",
					title: "ENG-412 Checkout total ignores discount",
					meta: "Linear",
					messages: [
						{ who: "Priya", time: "09:14", text: "@zuse can you take this one?" },
						{ who: "Zuse", time: "09:14", text: "Read the issue and 3 comments. Starting now." },
						{ who: "Zuse", time: "09:40", text: "Fix in #507, moved the issue to In Review." },
					],
				},
			},
			{
				title: "Context from every tool",
				body: "The ticket, the thread and the error are all in the agent's context before it writes a line.",
				scene: {
					kind: "list",
					title: "Context",
					rows: [
						{ brand: "linear", label: "ENG-412", detail: "Checkout total ignores discount", value: "Read", tone: "ok" },
						{ brand: "slack", label: "#checkout thread", detail: "8 messages", value: "Read", tone: "ok" },
						{ brand: "github", label: "Last 5 commits to cart.ts", value: "Read", tone: "ok" },
					],
				},
			},
			{
				title: "Bring your own tools",
				body: "Add MCP servers and skills, and share them with your team or keep them personal.",
				scene: {
					kind: "list",
					title: "Plugins",
					rows: [
						{ brand: "github", label: "GitHub", value: "Connected", tone: "ok" },
						{ brand: "notion", label: "Notion", value: "Connected", tone: "ok" },
						{ icon: "code", label: "internal-docs", detail: "MCP server", value: "Connected", tone: "ok" },
					],
				},
			},
			{
				title: "Signed in once",
				body: "Connect each tool in settings. Zuse never asks for a password in chat.",
				scene: {
					kind: "list",
					title: "Connect Linear",
					rows: [
						{ brand: "linear", label: "Linear", detail: "Read issues, update status", value: "Sign in", tone: "lit" },
					],
					foot: "Opens Linear in your browser.",
				},
			},
		],
	},

	"computer-use": {
		lead: "Some changes can't be checked from the terminal: a button that doesn't respond, a dialog that renders wrong. With computer use, the agent opens the app on your Mac and checks its own work, while you watch and stay in control.",
		stories: [
			{
				title: "Check the change in the real app",
				body: "The agent opens the app, clicks through the change and tells you what it saw.",
				scene: {
					kind: "thread",
					title: "Fix the discount total",
					meta: "Computer use on",
					messages: [
						{ who: "Claude Code", time: "14:02", text: "Opened checkout in Safari, applied SPRING." },
						{ who: "Claude Code", time: "14:03", text: "Total shows $38.40, matches the discount.", tag: "Checked", tone: "ok" },
					],
				},
			},
			{
				title: "Off until you turn it on",
				body: "Allow it for the next message or the whole chat. It switches off when the turn ends.",
				scene: {
					kind: "list",
					title: "Computer use",
					rows: [
						{ label: "Off", detail: "No access to your screen" },
						{ label: "Next message", detail: "Ends when this turn ends", value: "Selected", tone: "lit" },
						{ label: "Keep on in this chat", detail: "Until you turn it off" },
					],
				},
			},
			{
				title: "You approve what it does",
				body: "Approve actions one by one, or let a reviewer approve routine clicks for you.",
				scene: {
					kind: "thread",
					title: "Approval",
					messages: [
						{ who: "Claude Code", time: "14:05", text: "Open System Settings › Notifications?", tag: "Needs you", tone: "wait" },
						{ who: "Maya", time: "14:05", text: "Approved." },
					],
				},
			},
			{
				title: "Watch it live, stop it any time",
				body: "A floating preview shows the window it's using. Press Escape to stop.",
				scene: {
					kind: "list",
					title: "Preview",
					meta: "Safari · checkout",
					rows: [
						{ icon: "cursor", label: "Clicked “Apply code”", value: "Done", tone: "ok" },
						{ icon: "cursor", label: "Typed SPRING", value: "Done", tone: "ok" },
						{ icon: "cursor", label: "Clicking “Pay $38.40”", value: "Now", tone: "work" },
					],
				},
			},
		],
	},

	simulators: {
		lead: "Mobile changes are only done when they work on a device, and setting up simulators and test phones takes time. Agents in Zuse install your build on a local simulator or a Revyl cloud phone, tap through it and show you screenshots.",
		stories: [
			{
				title: "Any phone, local or in the cloud",
				body: "Pick a simulator on your Mac or any iPhone and Android model from Revyl's cloud.",
				scene: {
					kind: "list",
					title: "Device",
					rows: [
						{ icon: "phone", label: "iPhone 16", detail: "iOS 26.2", value: "Revyl cloud", tone: "lit" },
						{ icon: "phone", label: "Pixel 9", detail: "Android 15", value: "Revyl cloud" },
						{ icon: "phone", label: "iPhone 16 Pro", detail: "iOS 26.2", value: "This Mac" },
					],
				},
			},
			{
				title: "It installs and taps through",
				body: "The agent installs the build, launches it and taps through the screen it changed.",
				scene: {
					kind: "list",
					title: "Test the new sign-in",
					meta: "iPhone 16",
					rows: [
						{ label: "Installed build 482", value: "Done", tone: "ok" },
						{ label: "Typed email and password", value: "Done", tone: "ok" },
						{ label: "Tapped Sign in", value: "Done", tone: "ok" },
					],
				},
			},
			{
				title: "Screenshots in the chat",
				body: "See what the agent saw next to the change, before you open the pull request.",
				scene: {
					kind: "thread",
					title: "Test the new sign-in",
					messages: [
						{ who: "Codex", time: "12:30", text: "Sign-in works. The error state overlaps the keyboard." },
						{ who: "Codex", time: "12:34", text: "Fixed the inset. Screenshot attached.", tag: "Checked", tone: "ok" },
					],
				},
			},
			{
				title: "No idle phones on the bill",
				body: "Cloud phones belong to one chat and stop when it closes.",
				scene: {
					kind: "list",
					title: "Cloud phones",
					rows: [
						{ icon: "phone", label: "iPhone 16", detail: "Test the new sign-in", value: "Running", tone: "work" },
						{ icon: "phone", label: "Pixel 9", detail: "Chat closed", value: "Stopped", tone: "muted" },
					],
				},
			},
		],
	},
};

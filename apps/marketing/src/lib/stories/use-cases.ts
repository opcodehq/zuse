import type { PageStory } from "@/lib/pages";

/** The longer explanation on each use-case page: the idea, then four moments that show it. */
export const USE_CASE_STORIES: Record<string, PageStory> = {
	"bug-fixing": {
		lead: "Most bugs sit in a queue because someone has to stop what they're doing, read the stack trace and find the line. With Zuse, an agent picks up the error the moment it comes in, works out the cause on its own branch, and hands you a fix with a test. Your job is to review it.",
		stories: [
			{
				title: "The error reaches an agent first",
				body: "A new Sentry error starts a run, with the stack trace and the Linear issue already attached.",
				scene: {
					kind: "list",
					title: "TypeError in checkout totals",
					meta: "Sentry · 214 events",
					rows: [
						{ label: "Error received", detail: "cart.ts:88 · total is undefined", value: "09:02", tone: "muted", icon: "bug" },
						{ label: "Linked issue", detail: "ENG-1432 · Checkout shows NaN", value: "Linked", tone: "ok", brand: "linear" },
						{ label: "Run started", detail: "zuse/fix-checkout-totals", value: "Running", tone: "work", brand: "claude" },
					],
				},
			},
			{
				title: "It finds the cause, not just the line",
				body: "The agent reads the code around the crash and explains why it happens before it writes the fix.",
				scene: {
					kind: "thread",
					title: "Fix checkout totals",
					meta: "Running · 6m",
					messages: [
						{ who: "Claude Code", time: "09:04", text: "Discounts set total to undefined when the cart is empty." },
						{ who: "Claude Code", time: "09:07", text: "Guarded the empty cart and added a regression test." },
					],
				},
			},
			{
				title: "Tested before you see it",
				body: "Your test suite runs on the branch, so the pull request shows up green or doesn't show up at all.",
				scene: {
					kind: "list",
					title: "zuse/fix-checkout-totals",
					meta: "+18 −3",
					rows: [
						{ label: "Regression test", detail: "empty cart with a discount", value: "Added", tone: "lit" },
						{ label: "Unit tests", value: "Passed", tone: "ok" },
						{ label: "Type check", value: "Passed", tone: "ok" },
						{ label: "Pull request", detail: "#618 · Fix NaN total on empty carts", value: "Opened", tone: "ok", brand: "github" },
					],
				},
			},
			{
				title: "The answer goes back where it started",
				body: "The thread that reported the bug hears about the fix, so nobody has to go looking for it.",
				scene: {
					kind: "thread",
					title: "#support",
					people: ["Priya", "Leo"],
					messages: [
						{ who: "Priya", time: "08:55", text: "Customers see NaN at checkout with an empty cart." },
						{ who: "Zuse", time: "09:11", text: "Fixed in #618, with a test. Ready for review." },
						{ who: "Leo", time: "09:20", text: "Merged, thanks.", tag: "Merged", tone: "ok" },
					],
				},
			},
		],
	},

	"code-review": {
		lead: "Pull requests wait for reviewers, and reviewers spend their time on things a careful second read would have caught. Zuse runs a review on your own plan, posts the findings on the right lines in GitHub, and can hand them straight back to an agent. People get to review the parts that need a person.",
		stories: [
			{
				title: "A careful first pass on every pull request",
				body: "Press Review and Zuse reads the whole change, then lists findings with their severity, file and lines.",
				scene: {
					kind: "list",
					title: "Review #482 · Stream large uploads",
					meta: "3 findings",
					rows: [
						{ label: "Upload stream isn't closed on error", detail: "upload.ts · lines 41–58", value: "High", tone: "wait" },
						{ label: "Zero-byte files skip validation", detail: "validate.ts · line 12", value: "Medium", tone: "wait" },
						{ label: "Unused import", detail: "routes.ts · line 3", value: "Low", tone: "muted" },
					],
				},
			},
			{
				title: "Findings where your team already looks",
				body: "The Zuse GitHub App posts the review on the pull request, so comments sit next to the code they're about.",
				scene: {
					kind: "thread",
					title: "#482 · Stream large uploads",
					people: ["Jun", "Maya"],
					messages: [
						{ who: "Zuse", time: "14:02", text: "upload.ts:41 · close the stream when the write fails." },
						{ who: "Jun", time: "14:10", text: "Good catch, that would leak file handles." },
					],
				},
			},
			{
				title: "A different model checks the work",
				body: "Have the agent that didn't write the change review it, so the same blind spot doesn't pass twice.",
				scene: {
					kind: "list",
					title: "Who did what",
					rows: [
						{ label: "Wrote the change", detail: "zuse/stream-uploads", value: "Claude Code", tone: "muted", brand: "claude" },
						{ label: "Reviewed it", detail: "3 findings", value: "Codex", tone: "lit", brand: "codex" },
						{ label: "Final approval", value: "Maya", tone: "ok" },
					],
				},
			},
			{
				title: "Comments go back to be fixed",
				body: "Send findings and red checks back to the agent instead of leaving them in a queue for tomorrow.",
				scene: {
					kind: "thread",
					title: "Stream large uploads",
					meta: "Fixing 2 findings",
					messages: [
						{ who: "Maya", time: "14:15", text: "Fix the two review findings, skip the import.", tag: "Sent back", tone: "lit" },
						{ who: "Claude Code", time: "14:22", text: "Both fixed. Tests pass, pushed to #482." },
					],
				},
			},
		],
	},

	migrations: {
		lead: "A big migration is rarely hard, just long. It touches hundreds of files, blocks other work for weeks and ends in a pull request nobody can review. Zuse splits it into small threads, runs them side by side in separate worktrees, and gives you pull requests you can actually read.",
		stories: [
			{
				title: "One goal, split into pieces",
				body: "An Intern turns the migration into threads by package or folder, each on its own branch.",
				scene: {
					kind: "list",
					title: "Move to React 19",
					meta: "5 threads",
					rows: [
						{ label: "packages/ui", detail: "zuse/react19-ui", value: "Done", tone: "ok", brand: "claude" },
						{ label: "packages/forms", detail: "zuse/react19-forms", value: "Working", tone: "work", brand: "codex" },
						{ label: "apps/web", detail: "zuse/react19-web", value: "Working", tone: "work", brand: "claude" },
						{ label: "apps/admin", detail: "zuse/react19-admin", value: "Needs you", tone: "wait", brand: "gemini" },
					],
				},
			},
			{
				title: "Ambiguous cases come to you",
				body: "When the right answer is a judgment call, the thread asks instead of guessing in the code.",
				scene: {
					kind: "thread",
					title: "apps/admin",
					meta: "Waiting on you",
					messages: [
						{ who: "Gemini", time: "11:20", text: "The old chart library has no React 19 build.", tag: "Needs you", tone: "wait" },
						{ who: "Gemini", time: "11:20", text: "Replace it, or keep this page on a wrapper?" },
						{ who: "Ana", time: "11:34", text: "Replace it. Match the current colors." },
					],
				},
			},
			{
				title: "Pull requests small enough to review",
				body: "Each thread ends in its own pull request, so you merge the migration piece by piece.",
				scene: {
					kind: "list",
					title: "Pull requests",
					rows: [
						{ label: "#701 · Move packages/ui to React 19", value: "Merged", tone: "ok", brand: "github" },
						{ label: "#702 · Move packages/forms to React 19", value: "Checks running", tone: "work", brand: "github" },
						{ label: "#703 · Move apps/web to React 19", value: "Ready", tone: "lit", brand: "github" },
					],
					foot: "Each one is a few hundred lines, not a few thousand.",
				},
			},
			{
				title: "More threads than your laptop could run",
				body: "Send the threads to Zuse Cloud and each one gets its own computer while you keep working.",
				scene: {
					kind: "thread",
					title: "Move to React 19",
					people: ["Ana", "Sam"],
					meta: "Cloud",
					messages: [
						{ who: "Ana", time: "17:50", text: "Moving the rest to the cloud before I head out." },
						{ who: "Zuse", time: "08:30", text: "4 of 5 threads done. 1 waiting on Sam's answer." },
					],
				},
			},
		],
	},

	maintenance: {
		lead: "Dependency bumps, flaky tests and stale docs never feel urgent, so they pile up until they are. With Zuse you write each chore once as an automation, put it on a schedule, and review the result with your morning coffee.",
		stories: [
			{
				title: "Chores on a schedule",
				body: "Each chore is a saved task with an agent, a project and a time to run.",
				scene: {
					kind: "list",
					title: "Automations",
					rows: [
						{ label: "Upgrade dependencies", detail: "Every Monday at 8:00", value: "Active", tone: "ok", icon: "wrench" },
						{ label: "Find flaky tests", detail: "Every weekday at 7:00", value: "Active", tone: "ok", icon: "bug" },
						{ label: "Update docs after merges", detail: "On push to main", value: "Active", tone: "ok", brand: "github" },
					],
				},
			},
			{
				title: "Upgrades that explain themselves",
				body: "The agent bumps versions, fixes what breaks and tells you why each change was needed.",
				scene: {
					kind: "thread",
					title: "Upgrade dependencies",
					meta: "Monday 08:00",
					messages: [
						{ who: "Codex", time: "08:06", text: "Bumped 9 packages. One breaking change in the router." },
						{ who: "Codex", time: "08:14", text: "Updated 4 route files for the new API. Tests pass." },
					],
				},
			},
			{
				title: "The cause, not another retry",
				body: "Flaky tests get a real fix instead of a retry that hides the problem for another month.",
				scene: {
					kind: "thread",
					title: "Find flaky tests",
					people: ["Leo"],
					messages: [
						{ who: "Claude Code", time: "07:12", text: "auth.spec fails 1 in 20: two tests share one user." },
						{ who: "Claude Code", time: "07:19", text: "Gave each test its own user. 200 runs, 0 failures." },
						{ who: "Leo", time: "09:02", text: "Finally. Merging.", tag: "Approved", tone: "ok" },
					],
				},
			},
			{
				title: "Every run is kept",
				body: "See what each run did, what it cost and its output, or cancel one that's taking too long.",
				scene: {
					kind: "list",
					title: "Run history",
					meta: "Upgrade dependencies",
					rows: [
						{ label: "Monday, Dec 7", detail: "Opened #688", value: "Done", tone: "ok" },
						{ label: "Monday, Nov 30", detail: "Nothing needed upgrading", value: "Done", tone: "muted" },
						{ label: "Monday, Nov 23", detail: "Opened #651", value: "Done", tone: "ok" },
					],
				},
			},
		],
	},

	"mobile-qa": {
		lead: "A mobile change isn't done when the code compiles; someone still has to install the build and tap through the screen. Zuse lets the agent do that itself, on a local simulator or a Revyl cloud phone, and attach screenshots of what it saw before you open the pull request.",
		stories: [
			{
				title: "Pick any phone",
				body: "Use a simulator on your Mac, or any iPhone or Android model from Revyl's cloud.",
				scene: {
					kind: "list",
					title: "Devices",
					rows: [
						{ label: "iPhone 16", detail: "iOS 26.2", value: "Revyl cloud", tone: "lit", icon: "phone" },
						{ label: "Pixel 9", detail: "Android 15", value: "Revyl cloud", tone: "muted", icon: "phone" },
						{ label: "iPhone 16 Pro", detail: "iOS 26.2", value: "This Mac", tone: "muted", icon: "device" },
					],
				},
			},
			{
				title: "The agent installs and taps through",
				body: "After the change, the agent installs your build, opens the screen it touched and tries it.",
				scene: {
					kind: "thread",
					title: "Fix the sign-in button on small phones",
					meta: "iPhone 16",
					messages: [
						{ who: "Claude Code", time: "15:40", text: "Installed the build and opened Sign in." },
						{ who: "Claude Code", time: "15:41", text: "Tapped Sign in with the keyboard open. It works now." },
					],
				},
			},
			{
				title: "Proof in the chat",
				body: "Screenshots of the screen that changed land next to the diff, so you can see the fix.",
				scene: {
					kind: "list",
					title: "What the agent checked",
					rows: [
						{ label: "Sign in, keyboard open", detail: "iPhone 16 · screenshot", value: "Passed", tone: "ok", icon: "spark" },
						{ label: "Sign in, dark mode", detail: "iPhone 16 · screenshot", value: "Passed", tone: "ok", icon: "spark" },
						{ label: "Sign in, Android", detail: "Pixel 9 · screenshot", value: "Passed", tone: "ok", icon: "spark" },
					],
				},
			},
			{
				title: "No device lab to look after",
				body: "Cloud phones start for the chat and stop when it ends, so nothing sits idle.",
				scene: {
					kind: "thread",
					title: "Fix the sign-in button on small phones",
					people: ["Sam"],
					messages: [
						{ who: "Sam", time: "15:50", text: "Looks right on both. Ship it." },
						{ who: "Zuse", time: "15:51", text: "Chat closed. Cloud phones stopped.", tag: "Stopped", tone: "muted" },
					],
				},
			},
		],
	},

	"ship-from-anywhere": {
		lead: "Agents work in the background, but most tools still need you at your desk to check in, answer a question or merge. With Zuse a task moves from your laptop to the cloud when you leave, and your phone gets the moments that need you.",
		stories: [
			{
				title: "Start at your desk",
				body: "Kick off a task on your laptop with any agent, the same way you always do.",
				scene: {
					kind: "thread",
					title: "Add CSV export to reports",
					meta: "This Mac",
					messages: [
						{ who: "Maya", time: "17:40", text: "Add CSV export to the reports page, with tests." },
						{ who: "Codex", time: "17:42", text: "Planning it. Starting with the export endpoint." },
					],
				},
			},
			{
				title: "Move it to the cloud when you leave",
				body: "The chat and its changes move to a cloud computer, so closing the laptop doesn't stop the work.",
				scene: {
					kind: "list",
					title: "Add CSV export to reports",
					rows: [
						{ label: "Packed the chat and its changes", value: "Done", tone: "ok", icon: "layers" },
						{ label: "Started a cloud computer", value: "Done", tone: "ok", icon: "cloud" },
						{ label: "Codex keeps working", detail: "zuse/csv-export", value: "Running", tone: "work", brand: "codex" },
					],
				},
			},
			{
				title: "Your phone gets the questions",
				body: "When the agent needs a decision, you get a notification and answer it from wherever you are.",
				scene: {
					kind: "thread",
					title: "Add CSV export to reports",
					meta: "Cloud",
					messages: [
						{ who: "Codex", time: "18:25", text: "Include archived reports in the export?", tag: "Needs you", tone: "wait" },
						{ who: "Maya", time: "18:31", text: "No, only active ones." },
					],
				},
			},
			{
				title: "Merge from the train",
				body: "Review the summary and the checks on your phone, then merge without opening a laptop.",
				scene: {
					kind: "list",
					title: "#714 · Add CSV export to reports",
					meta: "+164 −12",
					rows: [
						{ label: "Tests", value: "Passed", tone: "ok" },
						{ label: "Type check", value: "Passed", tone: "ok" },
						{ label: "Merged from iPhone", detail: "Maya · 19:05", value: "Merged", tone: "lit", brand: "github" },
					],
				},
			},
		],
	},
};

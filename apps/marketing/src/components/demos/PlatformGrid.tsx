import { useRef } from "react";
import { Brand, type BrandName } from "./brands";
import { Blob } from "@/components/mascots/Blob";
import { AndroidRun, IosRun } from "./PhoneDuo";
import { useLoop } from "./use-loop";
import "./platform.css";

// Everything around the agents, as a bento of four tiles from the shared tile
// system (src/styles/tiles.css): an automation's trigger, run and result; the
// connected tools with one of them sending work in; an Intern splitting a goal
// into threads; and the run on iPhone and Android.

type Copy = { title: string; body: string };
type TileId = "automations" | "plugins" | "interns" | "mobile";

const ORDER: TileId[] = ["automations", "plugins", "interns", "mobile"];

export default function PlatformGrid({ tiles }: { tiles: Copy[] }) {
	const scenes: Record<TileId, React.ReactNode> = {
		automations: <Automations />,
		plugins: <Plugins />,
		interns: <Interns />,
		mobile: <Mobile />,
	};
	return (
		<div className="tiles tiles-bento pg">
			{ORDER.map((id, i) => (
				<article key={id} className="tile" data-tile={id}>
					<div className="tile-copy">
						<h3>{tiles[i].title}</h3>
						<p>{tiles[i].body}</p>
					</div>
					<div className="tile-art">{scenes[id]}</div>
				</article>
			))}
		</div>
	);
}

/** One of the bento's pictures on its own, for the product pages. */
export function PlatformScene({ id }: { id: TileId }) {
	const Scene = { automations: Automations, plugins: Plugins, interns: Interns, mobile: Mobile }[id];
	return (
		<div className="pg pg-solo" data-tile={id}>
			<div className="tile-art">
				<Scene />
			</div>
		</div>
	);
}

const Check = ({ size = 10 }: { size?: number }) => (
	<svg viewBox="0 0 16 16" width={size} height={size} fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
		<path d="m3.5 8.5 3 3 6-7" />
	</svg>
);

const PrIcon = ({ size = 16 }: { size?: number }) => (
	<svg viewBox="0 0 16 16" width={size} height={size} fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
		<circle cx="4.5" cy="3.5" r="1.5" />
		<circle cx="4.5" cy="12.5" r="1.5" />
		<circle cx="11.5" cy="12.5" r="1.5" />
		<path d="M4.5 5v6M11.5 11V7a2 2 0 0 0-2-2H8" />
	</svg>
);

/* ---------- Automations ---------- */

const TRIGGERS = [
	{ icon: "clock", label: "Every weekday at 9:00 AM", run: "Quarantined 3 flaky specs", pr: 512 },
	{ icon: "sentry", label: "New Sentry issue in checkout", run: "Fixed the TypeError in cart.ts", pr: 513 },
	{ icon: "hook", label: "Release branch cut", run: "Drafted release notes for 2.8", pr: 514 },
] as const;

function TriggerIcon({ icon }: { icon: (typeof TRIGGERS)[number]["icon"] }) {
	if (icon === "sentry") return <span className="pg-sentry" style={{ width: 16, height: 16 }} />;
	if (icon === "clock")
		return (
			<svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
				<circle cx="8" cy="8" r="6" />
				<path d="M8 4.5V8l2.2 1.4" />
			</svg>
		);
	return (
		<svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
			<circle cx="5" cy="4" r="1.6" />
			<circle cx="5" cy="12" r="1.6" />
			<circle cx="11" cy="6" r="1.6" />
			<path d="M5 5.6v4.8M11 7.6c0 2.4-2 2.8-4.4 3.6" />
		</svg>
	);
}

function Automations() {
	const root = useRef<HTMLDivElement>(null);
	const { t, loop, still } = useLoop(root, 7600);
	const trigger = TRIGGERS[loop % TRIGGERS.length];
	const fired = t > 500;
	const reached = t > 1300;
	const done = t > 3600;
	const opened = t > 4300;

	return (
		<div ref={root} className="pa pg-fade" data-fading={(!still && t > 7200) || undefined}>
			<div className="pa-title">
				<span className="pa-live" />
				<b>Triage on autopilot</b>
				<span>Active</span>
			</div>
			<ol className="pa-steps">
				<li className="pa-step fill" data-lit={fired || undefined} style={{ "--fill": reached ? 1 : 0 } as React.CSSProperties}>
					<span className="pa-icon">
						<TriggerIcon icon={trigger.icon} />
					</span>
					<span key={trigger.label} className="pa-v pg-rise">
						{trigger.label}
					</span>
					<span className="pa-k">When</span>
				</li>
				<li className="pa-step fill" data-lit={(reached && !done) || undefined} data-idle={!reached || undefined} style={{ "--fill": done ? 1 : 0 } as React.CSSProperties}>
					<span className="pa-icon">
						<Brand name="claude" size={16} />
					</span>
					<span className="pa-v">{reached ? trigger.run : "Claude Code is waiting"}</span>
					<span className="pa-k">
						{done ? (
							<span className="pg-check">
								<Check />
							</span>
						) : reached ? (
							<span className="pg-spin" />
						) : (
							"Then"
						)}
					</span>
				</li>
				<li className="pa-step fill" data-idle={!opened || undefined}>
					<span className="pa-icon">
						<PrIcon />
					</span>
					<span className="pa-v">{opened ? `Opened PR #${trigger.pr}` : "Pull request"}</span>
					<span className="pa-k">{opened ? "just now" : "Result"}</span>
				</li>
			</ol>
		</div>
	);
}

/* ---------- Plugins ---------- */

type Tool = { id: string; label: string; brand?: BrandName };
// Flat marks only (no app-icon tiles), so the row reads as one family in both
// themes. Sentry has no Brand entry: it is drawn as a mask in the ink color.
const TOOLS: Tool[] = [
	{ id: "slack", label: "Slack", brand: "slack" },
	{ id: "linear", label: "Linear", brand: "linear" },
	{ id: "github", label: "GitHub", brand: "github" },
	{ id: "sentry", label: "Sentry" },
	{ id: "notion", label: "Notion", brand: "notion" },
	{ id: "gitlab", label: "GitLab", brand: "gitlab" },
];
const EVENTS: { tool: string; text: string }[] = [
	{ tool: "slack", text: "@zuse picked up a request in #bugs" },
	{ tool: "linear", text: "ENG-142 moved to In Review" },
	{ tool: "sentry", text: "Checkout error resolved by PR #418" },
	{ tool: "notion", text: "Q4 spec attached as context" },
	{ tool: "github", text: "Review comment addressed on #479" },
];

function ToolMark({ tool, size }: { tool: Tool; size: number }) {
	if (tool.brand) return <Brand name={tool.brand} size={size} />;
	return <span className="pg-sentry" style={{ width: size, height: size }} />;
}

function Plugins() {
	const root = useRef<HTMLDivElement>(null);
	const { loop } = useLoop(root, 2800);
	const event = EVENTS[loop % EVENTS.length];
	const from = TOOLS.find((tool) => tool.id === event.tool) ?? TOOLS[0];
	return (
		<div ref={root} className="pp">
			<div className="pp-grid" aria-hidden="true">
				{TOOLS.map((tool) => (
					<span key={tool.id} className="pp-mark raised" data-on={tool.id === event.tool || undefined} title={tool.label}>
						<ToolMark tool={tool} size={26} />
					</span>
				))}
			</div>
			<div key={loop} className="pp-event pg-rise">
				<span className="pp-event-mark raised">
					<ToolMark tool={from} size={14} />
				</span>
				<span className="pp-event-text">{event.text}</span>
				<span className="pp-event-when">now</span>
			</div>
		</div>
	);
}

/* ---------- Interns ---------- */

const THREADS: { title: string; agent: BrandName; prs: number }[] = [
	{ title: "Search filters by date range", agent: "claude", prs: 2 },
	{ title: "Offline mode in the iOS app", agent: "codex", prs: 3 },
	{ title: "Invite teammates in onboarding", agent: "antigravity", prs: 1 },
	{ title: "Rate limit headers on the API", agent: "opencode", prs: 2 },
];

const MergeIcon = () => (
	<svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
		<circle cx="4.5" cy="3.5" r="1.5" />
		<circle cx="4.5" cy="12.5" r="1.5" />
		<circle cx="11.5" cy="8" r="1.5" />
		<path d="M4.5 5v6M4.5 5c0 2.5 2 3 5.5 3" />
	</svg>
);

// Every row is on screen from the first frame, so the tile reads at a glance:
// one goal, four threads on four agents, then their pull requests landing.
function Interns() {
	const root = useRef<HTMLDivElement>(null);
	const { t, still } = useLoop(root, 10000);
	const ASK = 2;
	const doneAt = [1800, 2800, 4600, 3600];
	const asking = t > 2200 && t < 4000;
	const finished = THREADS.filter((_, i) => t > doneAt[i]).length;
	const prs = THREADS.reduce((n, th, i) => n + (t > doneAt[i] ? th.prs : 0), 0);
	const ready = finished === THREADS.length;
	const pressed = t > 6200 && t < 6450;
	const merged = t > 6450;

	return (
		<div ref={root} className="pz pg-fade" data-fading={(!still && t > 9600) || undefined}>
			<div className="pz-goal fill" data-lit>
				<Blob mascot="bolt" color="lime" size={30} mood={merged ? "done" : asking ? "needsYou" : "delegating"} />
				<span className="pz-goal-copy">
					<span className="pz-goal-who">Pebble split this goal across your agents</span>
					<span className="pz-goal-text">Ship everything in the Q4 roadmap</span>
				</span>
			</div>
			<ul className="pz-threads">
				{THREADS.map((th, i) => {
					const done = t > doneAt[i];
					const state = done ? "done" : i === ASK && asking ? "ask" : "work";
					return (
						<li key={th.title} className="pz-thread fill" data-state={state}>
							<span className="pz-agent">
								<Brand name={th.agent} size={16} />
							</span>
							<span className="pz-title">{th.title}</span>
							<span className="pz-status">
								{state === "done" ? (
									<span key="done" className="pz-prs pg-rise">
										<PrIcon size={12} />
										{th.prs} {th.prs === 1 ? "PR" : "PRs"}
									</span>
								) : state === "ask" ? (
									<span key="ask" className="pz-ask pg-rise">
										Needs you
									</span>
								) : (
									<span key="work" className="pz-work">
										<span className="pg-spin" />
										Working
									</span>
								)}
							</span>
						</li>
					);
				})}
			</ul>
			<div className="pz-foot">
				<span>
					{merged ? (
						"Shipped to main"
					) : (
						<>
							<b>{prs}</b> pull requests ready
						</>
					)}
				</span>
				<span className="pz-merge" data-ready={(ready && !merged) || undefined} data-pressed={pressed || undefined} data-merged={merged || undefined}>
					{merged ? <Check size={12} /> : <MergeIcon />}
					{merged ? "Merged" : "Merge all"}
				</span>
			</div>
		</div>
	);
}

/* ---------- Mobile ---------- */

function Mobile() {
	return (
		<div className="pg-phones">
			<div className="pg-phone-slot pg-phone-ios">
				<IosRun />
			</div>
			<div className="pg-phone-slot pg-phone-android">
				<AndroidRun />
			</div>
		</div>
	);
}

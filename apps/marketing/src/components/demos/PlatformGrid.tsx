import { useRef } from "react";
import { Brand, type BrandName } from "./brands";
import { Mascot } from "./Mascots";
import { AndroidRun, IosRun } from "./PhoneDuo";
import { progress, useLoop } from "./use-loop";

// Everything around the agents, as four lit tiles: an automation firing, the
// plugins wired into Zuse, a cloud computer working while the laptop sleeps,
// Zappers running a whole roadmap, and the run on iPhone and Android.

type Copy = { title: string; body: string };
export type TileId = "automations" | "plugins" | "zappers" | "mobile";

const ORDER: TileId[] = ["automations", "plugins", "zappers", "mobile"];

export default function PlatformGrid({ tiles }: { tiles: Copy[] }) {
	const scenes: Record<TileId, React.ReactNode> = {
		automations: <Automations />,
		plugins: <Plugins />,
		zappers: <Zappers />,
		mobile: <Mobile />,
	};
	return (
		<div className="pg">
			{ORDER.map((id, i) => (
				<article key={id} className="pg-cell" data-tile={id}>
					<header className="pg-head">
						<TileIcon id={id} />
						<h3>{tiles[i].title}</h3>
					</header>
					<div className="pg-stage">
						<div className="pg-ground" />
						{scenes[id]}
					</div>
					<p className="pg-body">{tiles[i].body}</p>
				</article>
			))}
		</div>
	);
}

function TileIcon({ id }: { id: TileId }) {
	const paths: Record<TileId, React.ReactNode> = {
		automations: <path d="M13 2 4 14h7l-1 8 9-12h-7l1-8Z" />,
		plugins: (
			<>
				<path d="M9 2v5M15 2v5" />
				<path d="M6 7h12v4a6 6 0 0 1-12 0V7Z" />
				<path d="M12 17v5" />
			</>
		),
		zappers: (
			<>
				<rect x="4" y="5" width="16" height="15" rx="5" />
				<path d="M9.5 11v2.5M14.5 11v2.5" />
			</>
		),
		mobile: (
			<>
				<rect x="6" y="2" width="12" height="20" rx="3" />
				<path d="M10.5 18.5h3" />
			</>
		),
	};
	return (
		<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
			{paths[id]}
		</svg>
	);
}

function Check({ size = 11 }: { size?: number }) {
	return (
		<svg viewBox="0 0 16 16" width={size} height={size} fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
			<path d="m3.5 8.5 3 3 6-7" />
		</svg>
	);
}

/* Automations: a trigger fires, the run walks down to its action, and the
   result lands in the run log. The trigger changes every loop. */

const TRIGGERS = [
	{ icon: "clock", label: "Every weekday at 9:00 AM", run: "Quarantined 3 flaky specs", pr: 512 },
	{ icon: "sentry", label: "New Sentry issue in checkout", run: "Fixed TypeError in cart.ts", pr: 513 },
	{ icon: "hook", label: "POST /hooks/release-cut", run: "Drafted release notes for 2.8", pr: 514 },
] as const;

export function Automations() {
	const root = useRef<HTMLDivElement>(null);
	const { t, loop } = useLoop(root, 7000);
	const trigger = TRIGGERS[loop % TRIGGERS.length];
	const fired = t > 700;
	const travel = progress(t, 900, 2000);
	const working = t > 2000 && t < 4200;
	const done = t > 4200;
	const logged = t > 4600;
	const past = TRIGGERS[(loop + TRIGGERS.length - 1) % TRIGGERS.length];

	return (
		<div ref={root} className="pg-card pg-auto" data-fading={t > 6600 || undefined}>
			<div className="pg-auto-title">
				<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinejoin="round" aria-hidden="true">
					<path d="M13 2 4 14h7l-1 8 9-12h-7l1-8Z" />
				</svg>
				Triage on autopilot
				<span className="pg-pill ml-auto">
					<span className="pg-live" /> Active
				</span>
			</div>
			<div className="pg-label">Trigger</div>
			<div className="pg-row" data-lit={fired || undefined}>
				{trigger.icon === "sentry" ? (
					<img src="/brands/sentry.svg" alt="" width="14" height="14" className="rounded-[3px]" />
				) : trigger.icon === "clock" ? (
					<svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
						<circle cx="8" cy="8" r="6" />
						<path d="M8 4.5V8l2.2 1.4" />
					</svg>
				) : (
					<span className="pg-mono-ico">{"{}"}</span>
				)}
				<span key={trigger.label} className="pg-swap">
					{trigger.label}
				</span>
			</div>
			<div className="pg-wire">
				<span className="pg-spark" style={{ top: `${travel * 100}%`, opacity: travel > 0 && travel < 1 ? 1 : 0 }} />
			</div>
			<div className="pg-label">Action</div>
			<div className="pg-row" data-lit={working || done || undefined}>
				<Brand name="claude" size={13} />
				<span className="truncate">{trigger.run}</span>
				<span className="ml-auto flex items-center">
					{working ? <span className="pg-spin" /> : done ? <span className="pg-ok"><Check /></span> : null}
				</span>
			</div>
			<div className="pg-log">
				<div className="pg-log-row" data-on={logged || undefined}>
					<span className="pg-ok"><Check size={10} /></span>
					<span className="truncate">Opened PR #{trigger.pr}</span>
					<span className="pg-faint ml-auto">just now</span>
				</div>
				<div className="pg-log-row" data-on>
					<span className="pg-ok"><Check size={10} /></span>
					<span className="truncate">Opened PR #{past.pr}</span>
					<span className="pg-faint ml-auto">2h ago</span>
				</div>
			</div>
		</div>
	);
}

/* Plugins: the tools Zuse connects to, orbiting the app. Every few seconds
   one of them sends something in and a toast says what. */

type Orbiter = { brand?: BrandName; img?: string; label: string };
const INNER: Orbiter[] = [
	{ brand: "slack", label: "Slack" },
	{ brand: "linear", label: "Linear" },
	{ brand: "github", label: "GitHub" },
];
const OUTER: Orbiter[] = [
	{ img: "/brands/notion.png", label: "Notion" },
	{ img: "/brands/sentry.svg", label: "Sentry" },
	{ img: "/brands/figma.jpg", label: "Figma" },
	{ img: "/brands/vercel.png", label: "Vercel" },
	{ brand: "gitlab", label: "GitLab" },
	{ img: "/brands/supabase.jpg", label: "Supabase" },
];
const EVENTS: { from: Orbiter; text: string }[] = [
	{ from: INNER[0], text: "@zuse picked up a request in #feature-requests" },
	{ from: INNER[1], text: "ENG-142 moved to In Review" },
	{ from: OUTER[1], text: "Issue resolved by PR #418" },
	{ from: OUTER[0], text: "Spec linked to the run as context" },
	{ from: INNER[2], text: "Review comment addressed on #479" },
];

function OrbitIcon({ o }: { o: Orbiter }) {
	return (
		<span className="pg-orb" title={o.label}>
			{o.brand ? (
				<Brand name={o.brand} size={20} color={o.brand === "github" ? "#0d0d0e" : undefined} />
			) : (
				<img src={o.img} alt="" width="40" height="40" />
			)}
		</span>
	);
}

export function Plugins() {
	const root = useRef<HTMLDivElement>(null);
	const { loop } = useLoop(root, 2600);
	const event = EVENTS[loop % EVENTS.length];
	return (
		<div ref={root} className="pg-plugins">
			<div className="pg-ring pg-ring-outer">
				{OUTER.map((o, i) => (
					<span key={o.label} className="pg-slot" style={{ "--a": `${(360 / OUTER.length) * i}deg` } as React.CSSProperties}>
						<OrbitIcon o={o} />
					</span>
				))}
			</div>
			<div className="pg-ring pg-ring-inner">
				{INNER.map((o, i) => (
					<span key={o.label} className="pg-slot" style={{ "--a": `${(360 / INNER.length) * i + 30}deg` } as React.CSSProperties}>
						<OrbitIcon o={o} />
					</span>
				))}
			</div>
			<div className="pg-core">
				<Brand name="zuse" size={26} color="#0d0d0e" />
			</div>
			<div key={loop} className="pg-toast">
				<OrbitIcon o={event.from} />
				<span className="truncate">{event.text}</span>
			</div>
		</div>
	);
}

/* Zappers: one goal in, a coordinator splits it into threads across agents,
   the threads come back as pull requests, and "Merge all" lands them. */

const THREADS: { title: string; agent: BrandName; prs: number }[] = [
	{ title: "Search filters by date range", agent: "claude", prs: 2 },
	{ title: "Offline mode in the iOS app", agent: "codex", prs: 3 },
	{ title: "Invite teammates in onboarding", agent: "antigravity", prs: 1 },
	{ title: "Rate limit headers on the API", agent: "opencode", prs: 2 },
];

const MergeIcon = ({ size = 13 }: { size?: number }) => (
	<svg viewBox="0 0 16 16" width={size} height={size} fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
		<circle cx="4.5" cy="3.5" r="1.5" />
		<circle cx="4.5" cy="12.5" r="1.5" />
		<circle cx="11.5" cy="8" r="1.5" />
		<path d="M4.5 5v6M4.5 5c0 2.5 2 3 5.5 3" />
	</svg>
);

const PrIcon = () => (
	<svg viewBox="0 0 16 16" width="11" height="11" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" aria-hidden="true">
		<circle cx="4.5" cy="3.5" r="1.5" />
		<circle cx="4.5" cy="12.5" r="1.5" />
		<circle cx="11.5" cy="12.5" r="1.5" />
		<path d="M4.5 5v6M11.5 11V7a2 2 0 0 0-2-2H8" />
	</svg>
);

export function Zappers() {
	const root = useRef<HTMLDivElement>(null);
	const { t } = useLoop(root, 9600);
	const shown = THREADS.filter((_, i) => t > 900 + i * 320).length;
	const doneAt = (i: number) => 2800 + i * 950;
	const asking = t > 3300 && t < 5000;
	const prs = THREADS.reduce((n, th, i) => n + (t > doneAt(i) ? th.prs : 0), 0);
	const ready = t > doneAt(THREADS.length - 1) + 300;
	const pressed = t > 7400 && t < 7700;
	const merged = t > 7700;
	const state = merged ? "Shipped" : asking ? "Needs you" : ready ? "Ready" : "Delegating";
	return (
		<div ref={root} className="zz" data-fading={t > 9200 || undefined}>
			<div className="zz-crew">
				<Mascot kind="cube" size={58} delay={0.4} className="zz-m1" />
				<Mascot kind="bolt" size={112} className="zz-m2" />
				<Mascot kind="drop" size={54} delay={0.9} className="zz-m3" />
			</div>
			<div className="pg-card zz-card">
				<div className="zz-head">
					<Mascot kind="bolt" size={22} bare />
					<span className="zz-name">Pebble</span>
					<span className="zz-tag">Zapper</span>
					<span className="zz-state" data-state={state}>
						<span className="zz-dot" />
						{state}
					</span>
				</div>
				<div className="zz-ask">
					<span className="zz-ask-avatar">
						<Brand name="boxd" size={11} color="#f4f4f5" />
					</span>
					<span className="truncate">Ship everything in the Q4 roadmap</span>
				</div>
				<div className="zz-meta">
					<span>Read q4-roadmap.md</span>
					<span>·</span>
					<span>{shown} threads</span>
				</div>
				<div className="zz-threads">
					{THREADS.map((th, i) => {
						const done = t > doneAt(i);
						return (
							<div key={th.title} className="zz-thread" data-on={i < shown || undefined}>
								<span className="zz-agent">
									<Brand name={th.agent} size={14} />
								</span>
								<span className="truncate">{th.title}</span>
								<span className="zz-status">
									{i === 2 && asking ? (
										<span className="zz-badge">1</span>
									) : done ? (
										<span className="zz-prs">
											<PrIcon />
											{th.prs}
										</span>
									) : (
										<span className="pg-spin" />
									)}
								</span>
							</div>
						);
					})}
				</div>
				<div className="zz-foot">
					<span className="zz-count">
						<b>{prs}</b> PRs ready
					</span>
					<span className="zz-merge" data-ready={ready || undefined} data-pressed={pressed || undefined} data-merged={merged || undefined}>
						<MergeIcon />
						{merged ? "Merged" : "Merge all"}
					</span>
				</div>
			</div>
		</div>
	);
}

/* Mobile: the same run on an iPhone and an Android phone, drawn from the apps. */

export function Mobile() {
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

/** One platform scene on its own lit ground, for the product pages. */
export function PlatformScene({ id }: { id: TileId }) {
	const scenes: Record<TileId, React.ReactNode> = {
		automations: <Automations />,
		plugins: <Plugins />,
		zappers: <Zappers />,
		mobile: <Mobile />,
	};
	return (
		<div className="pg pg-solo">
			<div className="pg-cell" data-tile={id}>
				<div className="pg-stage">
					<div className="pg-ground" />
					{scenes[id]}
				</div>
			</div>
		</div>
	);
}

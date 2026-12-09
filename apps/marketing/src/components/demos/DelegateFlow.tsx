import { useRef } from "react";
import { BRANDS, Brand, type BrandName } from "./brands";
import { progress, useLoop } from "./use-loop";

// Tag @zuse, get work back: three cards on one clock. Someone mentions @zuse
// where the work is, an agent picks it up on a cloud computer, and a pull
// request comes back. Each loop is a different source, task and agent.

type Run = {
	source: BrandName;
	where: string;
	who: string;
	ask: string;
	title: string;
	agent: BrandName;
	add: number;
	del: number;
	steps: [string, string, string];
	pr: number;
};

const RUNS: Run[] = [
	{
		source: "slack",
		where: "#eng-checkout",
		who: "Maya",
		ask: "fix the flaky checkout test",
		title: "Fix the flaky checkout test",
		agent: "claude",
		add: 38,
		del: 12,
		steps: ["Reproducing the failure", "Patching the retry logic", "24 tests passing"],
		pr: 482,
	},
	{
		source: "linear",
		where: "ENG-142",
		who: "Dev",
		ask: "add notification preferences to settings",
		title: "Add notification preferences",
		agent: "codex",
		add: 214,
		del: 9,
		steps: ["Reading the ticket", "Building the settings panel", "Preview deployed"],
		pr: 483,
	},
	{
		source: "github",
		where: "acme/web · PR #479",
		who: "sam-k",
		ask: "this never awaits, can you fix it?",
		title: "Await the response in the API handler",
		agent: "gemini",
		add: 4,
		del: 2,
		steps: ["Tracing the handler", "Awaiting the response", "Checks passing"],
		pr: 484,
	},
	{
		source: "gitlab",
		where: "infra!311",
		who: "Ana",
		ask: "bump node to 24 across the services",
		title: "Upgrade services to Node 24",
		agent: "opencode",
		add: 61,
		del: 58,
		steps: ["Updating the images", "Fixing two type errors", "Pipeline green"],
		pr: 485,
	},
];

const PICKER: BrandName[] = ["opencode", "claude", "codex", "gemini", "antigravity"];
const LOOP = 12000;
const ROW = 40;

type Copy = { title: string; body: string };

export default function DelegateFlow({ cards }: { cards: Copy[] }) {
	const root = useRef<HTMLDivElement>(null);
	const { t, loop, still } = useLoop(root, LOOP);
	const run = RUNS[loop % RUNS.length];

	// Card 1: the mention
	const typed = run.ask.slice(0, Math.round(run.ask.length * progress(t, 600, 2600)));
	const sent = t > 2800;
	const replied = t > 3300;

	// Card 2: the cloud run
	const picking = t > 3300;
	const pick = PICKER.indexOf(run.agent);
	const roll = progress(t, 3300, 4500);
	const offset = (picking ? pick * roll : 0) * ROW;
	const booted = t > 4500;
	const seconds = picking ? Math.floor((t - 3300) / 140) : 0;

	// Card 3: what comes back
	const reviewing = t > 5400;
	const count = progress(t, 5400, 8400);
	const stage = t > 8400 ? 2 : t > 6900 ? 1 : 0;
	const ready = t > 8900;

	const fading = !still && (t > LOOP - 600 || t < 250);
	const active = !sent ? 0 : !reviewing ? 1 : 2;

	return (
		<div ref={root} className="dl" data-fading={fading || undefined}>
			{/* Assign from anywhere */}
			<Tile copy={cards[0]} active={active === 0} beam={t > 2800 && t < 3600}>
				<div className="dl-card">
					<div className="dl-card-head">
						<span className="dl-source" key={run.source}>
							<Brand name={run.source} size={15} />
						</span>
						<span className="dl-mono">{run.where}</span>
					</div>
					<div className="dl-msg">
						<span className="dl-avatar dl-avatar-boxd" title="boxd">
							<Brand name="boxd" size={14} color="#f4f4f5" />
						</span>
						<div className="min-w-0">
							<div className="dl-who">
								{run.who} <span className="dl-time">2:34 PM</span>
							</div>
							<p className="dl-text">
								<span className="dl-mention">@zuse</span> {typed}
								{!sent && <span className="dl-caret" />}
							</p>
						</div>
					</div>
					<div className="dl-reply" data-on={replied || undefined}>
						<span className="dl-avatar dl-avatar-zuse">
							<Brand name="zuse" size={12} />
						</span>
						<div className="min-w-0">
							<div className="dl-who">
								Zuse <span className="dl-app">APP</span>
							</div>
							<p className="dl-text">
								On it. Running {BRANDS[run.agent].label} in the cloud.
							</p>
						</div>
					</div>
				</div>
			</Tile>

			{/* Any agent, in the cloud */}
			<Tile copy={cards[1]} active={active === 1} beam={t > 5200 && t < 6000}>
				<div className="dl-card">
					<div className="dl-card-head">
						<Brand name="zuse" size={13} />
						<span className="dl-title">{run.title}</span>
					</div>
					<div className="dl-picker">
						<div className="dl-picker-rail" style={{ transform: `translateY(${-offset}px)` }}>
							{PICKER.map((name, i) => (
								<div key={name} className="dl-pick" data-on={(picking && roll === 1 && i === pick) || undefined}>
									<Brand name={name} size={15} />
									{BRANDS[name].label}
								</div>
							))}
						</div>
						<span className="dl-picker-frame" />
						<span className="dl-status" data-on={picking || undefined}>
							{booted ? <span className="dl-shimmer">thinking…</span> : <span className="dl-shimmer">booting…</span>}
						</span>
					</div>
					<div className="dl-vm">
						<span className="dl-dot" data-on={picking || undefined} />
						<span>Ubuntu 24.04 · 8 vCPU · 16 GB</span>
						<span className="dl-clock">
							{String(Math.floor(seconds / 60)).padStart(2, "0")}:{String(seconds % 60).padStart(2, "0")}
						</span>
					</div>
				</div>
			</Tile>

			{/* Review what comes back */}
			<Tile copy={cards[2]} active={active === 2}>
				<div className="dl-card">
					<div className="dl-card-head">
						<Brand name={run.source === "gitlab" ? "gitlab" : "github"} size={15} />
						<span className="dl-title">{run.title}</span>
						<span className="dl-mono ml-auto">#{run.pr}</span>
					</div>
					<div className="dl-diff">
						<span className="dl-add">+{Math.round(run.add * (reviewing ? count : 0))}</span>
						<span className="dl-del">−{Math.round(run.del * (reviewing ? count : 0))}</span>
						<span className="dl-files">{reviewing ? `${Math.max(1, Math.round(4 * count))} files` : "0 files"}</span>
					</div>
					<div className="dl-steps">
						{run.steps.map((label, i) => {
							const state = !reviewing || i > stage ? "todo" : i < stage || ready ? "done" : "now";
							return (
								<div key={label} className="dl-step" data-state={state}>
									<span className="dl-step-icon">
										{state === "done" ? (
											<svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
												<path d="m3.5 8.5 3 3 6-7" />
											</svg>
										) : state === "now" ? (
											<span className="dl-spin" />
										) : null}
									</span>
									{label}
									{state === "now" && "…"}
								</div>
							);
						})}
					</div>
					<div className="dl-merge" data-on={ready || undefined}>
						<svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round">
							<circle cx="4.5" cy="3.5" r="1.5" />
							<circle cx="4.5" cy="12.5" r="1.5" />
							<circle cx="11.5" cy="8" r="1.5" />
							<path d="M4.5 5v6M4.5 5c0 3 7 0 7 1.5" />
						</svg>
						{ready ? "Ready to merge" : "Waiting for checks"}
					</div>
				</div>
			</Tile>
		</div>
	);
}

function Tile({
	copy,
	active,
	beam,
	children,
}: {
	copy: Copy;
	active: boolean;
	beam?: boolean;
	children: React.ReactNode;
}) {
	return (
		<div className="dl-col">
			<h3 className="text-ink text-lg font-medium tracking-[-0.02em]">{copy.title}</h3>
			<p className="text-muted mt-1.5 max-w-[36ch] text-[15px] leading-relaxed">{copy.body}</p>
			<div className="dl-tile" data-active={active || undefined}>
				{children}
				{beam !== undefined && <span className="dl-beam" data-on={beam || undefined} />}
			</div>
		</div>
	);
}

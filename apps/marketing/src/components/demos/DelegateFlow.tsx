import { useRef } from "react";
import { Blob, type BlobColor } from "@/components/mascots/Blob";
import { BRANDS, Brand, type BrandName } from "./brands";
import { progress, useLoop } from "./use-loop";
import "./delegate.css";

// Tag @zuse, get work back: three cards on one clock. Someone mentions @zuse
// where the work is, one of the team's Interns answers and picks an agent on a
// cloud computer, and a pull request comes back. Each loop is a different
// source, Intern, task and agent.

type Run = {
	intern: { name: string; mascot: string; color: BlobColor };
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
		intern: { name: "Bean", mascot: "squire", color: "yellow" },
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
		intern: { name: "Comet", mascot: "ace", color: "coral" },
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
		intern: { name: "Hex", mascot: "hex", color: "violet" },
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
		intern: { name: "Pebble", mascot: "bolt", color: "lime" },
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

	return (
		<div ref={root} className="tiles tiles-3 dl" data-fading={fading || undefined}>
			{/* Assign from anywhere: the mention, then Zuse's reply */}
			<Tile copy={cards[0]}>
				<div className="dl-where">
					<span className="dl-source" key={run.source}>
						<Brand name={run.source} size={15} />
					</span>
					<span>{run.where}</span>
				</div>
				<div className="dl-msg fill" data-lit={(sent && !replied) || undefined}>
					<span className="dl-avatar dl-avatar-boxd" title="boxd">
						<Brand name="boxd" size={13} color="#f4f4f5" />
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
				<div className="dl-msg fill dl-reply" data-on={replied || undefined}>
					<span className="dl-avatar dl-avatar-intern">
						<Blob key={run.intern.mascot} mascot={run.intern.mascot} color={run.intern.color} size={26} mood={replied ? "awake" : "resting"} />
					</span>
					<div className="min-w-0">
						<div className="dl-who">
							{run.intern.name} <span className="dl-time">Intern</span>
						</div>
						<p className="dl-text">On it. Running {BRANDS[run.agent].label} in the cloud.</p>
					</div>
				</div>
			</Tile>

			{/* Any agent, in the cloud: the agent is picked, the computer boots */}
			<Tile copy={cards[1]}>
				<div className="dl-where">
					<Blob key={run.intern.mascot} mascot={run.intern.mascot} color={run.intern.color} size={18} mood={booted && !reviewing ? "working" : picking ? "delegating" : "awake"} />
					<span className="truncate">{run.title}</span>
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
					<span className="dl-picker-frame" data-on={(picking && roll === 1) || undefined} />
				</div>
				<div className="dl-vm fill" data-lit={booted || undefined}>
					<span className="dl-dot" data-on={picking || undefined} />
					<span className="truncate">{booted ? "Working on a cloud computer" : picking ? "Booting a cloud computer" : "Ubuntu 24.04 · 8 vCPU"}</span>
					<span className="dl-clock">
						{String(Math.floor(seconds / 60)).padStart(2, "0")}:{String(seconds % 60).padStart(2, "0")}
					</span>
				</div>
			</Tile>

			{/* Review what comes back: the pull request fills in and turns green */}
			<Tile copy={cards[2]}>
				<div className="dl-where">
					<Blob key={run.intern.mascot} mascot={run.intern.mascot} color={run.intern.color} size={18} mood={ready ? "done" : reviewing ? "working" : "awake"} />
					<span className="truncate">{run.title}</span>
					<span className="dl-mono">#{run.pr}</span>
				</div>
				<div className="dl-steps">
					{run.steps.map((label, i) => {
						const state = !reviewing || i > stage ? "todo" : i < stage || ready ? "done" : "now";
						return (
							<div key={label} className="dl-step fill" data-state={state}>
								<span className="dl-step-icon">
									{state === "done" ? (
										<svg viewBox="0 0 16 16" width="11" height="11" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
											<path d="m3.5 8.5 3 3 6-7" />
										</svg>
									) : state === "now" ? (
										<span className="dl-spin" />
									) : null}
								</span>
								<span className="truncate">{label}</span>
							</div>
						);
					})}
				</div>
				<div className="dl-foot">
					<span className="dl-diff">
						<span className="dl-add">+{Math.round(run.add * (reviewing ? count : 0))}</span>
						<span className="dl-del">−{Math.round(run.del * (reviewing ? count : 0))}</span>
					</span>
					<span className="dl-merge" data-on={ready || undefined}>
						{ready ? "Ready to merge" : "Waiting for checks"}
					</span>
				</div>
			</Tile>
		</div>
	);
}

function Tile({ copy, children }: { copy: Copy; children: React.ReactNode }) {
	return (
		<div className="tile">
			<div className="tile-copy">
				<h3>{copy.title}</h3>
				<p>{copy.body}</p>
			</div>
			<div className="tile-art dl-art">{children}</div>
		</div>
	);
}

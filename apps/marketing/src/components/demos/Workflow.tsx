import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Brand, type BrandName } from "./brands";
import { AppIcon } from "./zuse-ui";
import "./workflow.css";

// From one prompt to a merged pull request, as a diagram on one tile: what goes
// in on the left, the task working through its steps in the middle, what comes
// out on the right. Each card says one thing: a title and one picture. The
// lines are plain right angles; hovering a card lights the ones it is wired to.

const TASKS: { label: string; agent: BrandName }[] = [
	{ label: "Reproduce the redirect loop", agent: "claude" },
	{ label: "Patch the expired-session check", agent: "claude" },
	{ label: "Add regression tests", agent: "codex" },
	{ label: "Update the login copy", agent: "antigravity" },
	{ label: "Verify in the browser", agent: "codex" },
	{ label: "Open the pull request", agent: "claude" },
];

const SUBS: BrandName[] = ["claude", "codex", "antigravity"];

const TOOLS: { label: string; brand?: BrandName; glyph?: string }[] = [
	{ label: "GitHub", brand: "github" },
	{ label: "Linear", brand: "linear" },
	{ label: "Slack", brand: "slack" },
	{ label: "Notion", brand: "notion" },
	{ label: "review-pr", glyph: "/" },
];

const CHECKS = ["Tests", "Browser", "CI"];

const INPUTS = ["subs", "tools", "prompt"] as const;
const OUTPUTS = ["pr", "preview"] as const;
type CardId = (typeof INPUTS)[number] | (typeof OUTPUTS)[number] | "task";
type Path = { id: string; from: CardId; to: CardId; d: string };

/** A right-angle line from (x1, y1) to (x2, y2) that turns at `mx`, corners rounded. */
function elbow(x1: number, y1: number, x2: number, y2: number, mx: number, r = 12) {
	const dy = y2 - y1;
	if (Math.abs(dy) < 1) return `M${x1},${y1} H${x2}`;
	const k = Math.min(r, Math.abs(dy) / 2);
	const s = Math.sign(dy);
	return [
		`M${x1},${y1}`,
		`H${mx - k}`,
		`Q${mx},${y1} ${mx},${y1 + s * k}`,
		`V${y2 - s * k}`,
		`Q${mx},${y2} ${mx + k},${y2}`,
		`H${x2}`,
	].join(" ");
}

export default function Workflow() {
	const root = useRef<HTMLDivElement>(null);
	const cards = useRef<Partial<Record<CardId, HTMLDivElement | null>>>({});
	const [paths, setPaths] = useState<Path[]>([]);
	const [hover, setHover] = useState<CardId | null>(null);
	const [done, setDone] = useState(2);

	const measure = useCallback(() => {
		const box = root.current?.getBoundingClientRect();
		const task = cards.current.task?.getBoundingClientRect();
		if (!box || !task || window.innerWidth < 1024) {
			setPaths([]);
			return;
		}
		const rel = (r: DOMRect) => ({
			left: r.left - box.left,
			right: r.right - box.left,
			mid: r.top - box.top + r.height / 2,
		});
		const t = rel(task);
		const next: Path[] = [];
		for (const id of INPUTS) {
			const el = cards.current[id]?.getBoundingClientRect();
			if (!el) continue;
			const c = rel(el);
			next.push({ id, from: id, to: "task", d: elbow(c.right, c.mid, t.left, t.mid, (c.right + t.left) / 2) });
		}
		for (const id of OUTPUTS) {
			const el = cards.current[id]?.getBoundingClientRect();
			if (!el) continue;
			const c = rel(el);
			next.push({ id, from: "task", to: id, d: elbow(t.right, t.mid, c.left, c.mid, (t.right + c.left) / 2) });
		}
		setPaths(next);
	}, []);

	useLayoutEffect(() => {
		measure();
		const observer = new ResizeObserver(measure);
		if (root.current) observer.observe(root.current);
		return () => observer.disconnect();
	}, [measure]);

	useEffect(() => {
		if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
			setDone(TASKS.length);
			return;
		}
		const timer = window.setInterval(() => {
			setDone((n) => (n >= TASKS.length + 3 ? 0 : n + 1));
		}, 1100);
		return () => window.clearInterval(timer);
	}, []);

	const shown = Math.min(done, TASKS.length);
	const complete = shown === TASKS.length;
	const lit = (p: Path) => hover !== null && (p.from === hover || p.to === hover);
	const bind = (id: CardId) => ({
		ref: (el: HTMLDivElement | null) => {
			cards.current[id] = el;
		},
		onPointerEnter: () => setHover(id),
		onPointerLeave: () => setHover(null),
	});

	return (
		<div ref={root} className="wk">
			<svg className="wk-lines" aria-hidden="true">
				{paths.map((p) => (
					<path key={p.id} d={p.d} data-lit={lit(p) || undefined} />
				))}
			</svg>

			<div className="wk-grid">
				<div className="wk-col">
					<div className="wk-card" {...bind("subs")}>
						<p className="wk-title">Bring the plans you already pay for</p>
						<div className="wk-marks">
							{SUBS.map((b) => (
								<span key={b} className="wk-mark">
									<Brand name={b} size={20} />
								</span>
							))}
						</div>
					</div>
					<div className="wk-card" {...bind("tools")}>
						<p className="wk-title">Repos, skills and MCP servers</p>
						<div className="wk-chips">
							{TOOLS.map((tool) => (
								<span key={tool.label} className="wk-chip">
									{tool.brand ? <Brand name={tool.brand} size={14} /> : <span className="wk-glyph">{tool.glyph}</span>}
									{tool.label}
								</span>
							))}
						</div>
					</div>
					<div className="wk-card" {...bind("prompt")}>
						<p className="wk-title">Describe it anywhere</p>
						<div className="wk-input">
							<span className="truncate">Fix the login redirect loop</span>
							<span className="wk-send">
								<AppIcon name="arrowUp" size={13} />
							</span>
						</div>
					</div>
				</div>

				<div className="wk-card wk-task" {...bind("task")}>
					<div className="wk-task-head">
						<img src="/app-icon-72.webp" alt="" width={36} height={36} loading="lazy" decoding="async" className="wk-app" />
						<div className="min-w-0">
							<p className="wk-task-title">Fix the login redirect loop</p>
							<p className="wk-sub">{complete ? "Ready for review" : "3 agents working"}</p>
						</div>
					</div>
					<ol className="wk-steps">
						{TASKS.map((task, i) => {
							const state = i < shown ? "done" : i === shown ? "now" : "todo";
							return (
								<li key={task.label} className="wk-step" data-state={state}>
									<StepMark state={state} />
									<span className="truncate">{task.label}</span>
									<Brand name={task.agent} size={14} />
								</li>
							);
						})}
					</ol>
					<div className="wk-bar">
						<span style={{ transform: `scaleX(${shown / TASKS.length})` }} />
					</div>
					<p className="wk-sub">
						{shown} of {TASKS.length} steps done
					</p>
				</div>

				<div className="wk-col">
					<div className="wk-card" {...bind("pr")}>
						<p className="wk-title">A green pull request</p>
						<div className="wk-pr">
							<span className="wk-pr-icon">
								<AppIcon name="pullRequest" size={15} />
							</span>
							<span className="truncate">Fix the redirect loop</span>
							<span className="wk-faint">#482</span>
						</div>
						<p className="wk-diff">
							<span className="wk-add">+42</span> <span className="wk-del">−8</span> · fix-login → main
						</p>
						<div className="wk-checks">
							{CHECKS.map((c) => (
								<span key={c}>
									<StepMark state={complete ? "done" : "now"} />
									{c}
								</span>
							))}
						</div>
						<div className="wk-merge" data-ready={complete || undefined}>
							<AppIcon name="pullRequest" size={14} />
							Squash and merge
						</div>
					</div>
					<div className="wk-card" {...bind("preview")}>
						<p className="wk-title">A preview of every change</p>
						<div className="wk-browser">
							<div className="wk-url">
								<span className="wk-dots" />
								pr-482.zuse.dev
							</div>
							<div className="wk-page">
								<p className="wk-notice">Your session expired. Sign in again.</p>
								<span className="wk-field">you@acme.com</span>
								<span className="wk-button">Sign in</span>
							</div>
						</div>
					</div>
				</div>
			</div>
		</div>
	);
}

function StepMark({ state }: { state: "done" | "now" | "todo" }) {
	if (state === "done") {
		return (
			<span className="wk-mark-done">
				<svg viewBox="0 0 16 16" width="10" height="10" fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
					<path d="m4 8.5 2.5 2.5L12 5.5" />
				</svg>
			</span>
		);
	}
	if (state === "now") {
		return (
			<svg className="wk-mark-now" viewBox="0 0 16 16" aria-hidden="true">
				<circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeOpacity="0.18" strokeWidth="1.8" />
				<path d="M8 2a6 6 0 0 1 6 6" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
			</svg>
		);
	}
	return <span className="wk-mark-todo" />;
}

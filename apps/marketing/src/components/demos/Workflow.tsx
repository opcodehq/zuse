import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { BRANDS, Brand, type BrandName } from "./brands";
import { AppIcon } from "./zuse-ui";

// From one prompt to a merged pull request, as a diagram: what goes in on the
// left, the task fanning out to agents in the middle, what comes out on the
// right. The middle card works through its steps on a loop; hovering any
// card lights the lines it is wired to.

const TASKS: { label: string; agent: BrandName; time: string }[] = [
	{ label: "Reproduce the redirect loop", agent: "claude", time: "18s" },
	{ label: "Patch the expired-session check", agent: "claude", time: "41s" },
	{ label: "Add regression tests", agent: "codex", time: "33s" },
	{ label: "Update the login copy", agent: "antigravity", time: "9s" },
	{ label: "Verify in the browser", agent: "codex", time: "26s" },
	{ label: "Open pull request #482", agent: "claude", time: "4s" },
];

const SUBS: { brand: BrandName; plan: string }[] = [
	{ brand: "claude", plan: "Max plan" },
	{ brand: "codex", plan: "ChatGPT Pro" },
	{ brand: "antigravity", plan: "Google AI Pro" },
];

const TOOLS: { label: string; brand?: BrandName; img?: string; glyph?: string }[] = [
	{ label: "GitHub", brand: "github" },
	{ label: "Linear", brand: "linear" },
	{ label: "Sentry", img: "/brands/sentry.svg" },
	{ label: "Notion", brand: "notion" },
	{ label: "/review-pr", glyph: "/" },
	{ label: "postgres", glyph: "{}" },
];

const SOURCES: { label: string; brand?: BrandName }[] = [
	{ label: "Desktop" },
	{ label: "Slack", brand: "slack" },
	{ label: "Linear", brand: "linear" },
	{ label: "GitHub", brand: "github" },
];

const CHECKS = [
	{ name: "Unit tests", result: "124 passed" },
	{ name: "Browser check", result: "verified" },
	{ name: "CI", result: "3m 12s" },
];

const INPUTS = ["subs", "tools", "prompt"] as const;
const OUTPUTS = ["pr", "preview"] as const;
type CardId = (typeof INPUTS)[number] | (typeof OUTPUTS)[number] | "task";

type Path = { id: string; from: CardId; to: CardId; d: string };

export default function Workflow() {
	const root = useRef<HTMLDivElement>(null);
	const cards = useRef<Partial<Record<CardId, HTMLDivElement | null>>>({});
	const [paths, setPaths] = useState<Path[]>([]);
	const [hover, setHover] = useState<CardId | null>(null);
	const [done, setDone] = useState(2);

	const measure = useCallback(() => {
		const box = root.current?.getBoundingClientRect();
		const task = cards.current.task?.getBoundingClientRect();
		if (!box || !task || window.innerWidth < 900) {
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
		INPUTS.forEach((id, i) => {
			const el = cards.current[id]?.getBoundingClientRect();
			if (!el) return;
			const c = rel(el);
			const ty = t.mid + (i - 1) * 28;
			const mx = (c.right + t.left) / 2;
			next.push({ id, from: id, to: "task", d: `M${c.right},${c.mid} C${mx},${c.mid} ${mx},${ty} ${t.left},${ty}` });
		});
		OUTPUTS.forEach((id, i) => {
			const el = cards.current[id]?.getBoundingClientRect();
			if (!el) return;
			const c = rel(el);
			const ty = t.mid + (i === 0 ? -20 : 20);
			const mx = (t.right + c.left) / 2;
			next.push({ id, from: "task", to: id, d: `M${t.right},${ty} C${mx},${ty} ${mx},${c.mid} ${c.left},${c.mid}` });
		});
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
			setDone((n) => (n >= TASKS.length + 2 ? 0 : n + 1));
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
		"data-dim": hover !== null && hover !== id && hover !== "task" && id !== "task" ? "" : undefined,
	});

	return (
		<div ref={root} className="wf relative">
			<svg className="wf-lines pointer-events-none absolute inset-0 hidden h-full w-full lg:block" aria-hidden="true">
				{paths.map((p) => (
					<g key={p.id} data-lit={lit(p) || undefined}>
						<path d={p.d} className="wf-track" />
						<path d={p.d} className="wf-flow" />
					</g>
				))}
			</svg>

			<div className="relative grid gap-5 lg:grid-cols-[minmax(0,300px)_minmax(0,370px)_minmax(0,300px)] lg:items-center lg:justify-between">
				<div className="grid gap-4">
					<div className="wf-card" {...bind("subs")}>
						<WfLabel icon="automation" meta="3 connected">Your existing subscriptions</WfLabel>
						<ul className="wf-list mt-3">
							{SUBS.map((sub) => (
								<li key={sub.brand} className="wf-li">
									<span className="wf-li-logo">
										<Brand name={sub.brand} size={14} />
									</span>
									<span className="text-ink truncate font-medium">{BRANDS[sub.brand].label}</span>
									<span className="text-faint truncate">{sub.plan}</span>
									<span className="wf-on ml-auto" />
								</li>
							))}
						</ul>
					</div>
					<div className="wf-card" {...bind("tools")}>
						<WfLabel icon="folder" meta="acme/web">Repos, skills and MCP servers</WfLabel>
						<div className="mt-3 grid grid-cols-2 gap-1.5">
							{TOOLS.map((tool) => (
								<span key={tool.label} className="wf-chip">
									{tool.brand ? (
										<Brand name={tool.brand} size={12} />
									) : tool.img ? (
										<img src={tool.img} alt="" width={12} height={12} className="rounded-[3px]" />
									) : (
										<span className="wf-glyph">{tool.glyph}</span>
									)}
									<span className="truncate">{tool.label}</span>
									<span className="wf-on ml-auto" />
								</span>
							))}
						</div>
					</div>
					<div className="wf-card" {...bind("prompt")}>
						<WfLabel icon="chat">Describe it anywhere</WfLabel>
						<div className="wf-sources mt-3">
							{SOURCES.map((src, i) => (
								<span key={src.label} className="wf-source" data-on={i === 0 || undefined}>
									{src.brand ? <Brand name={src.brand} size={11} /> : <AppIcon name="monitor" size={11} />}
									{src.label}
								</span>
							))}
						</div>
						<div className="wf-input mt-2">
							<span className="truncate">Fix the login redirect loop</span>
							<span className="wf-send">
								<AppIcon name="arrowUp" size={12} />
							</span>
						</div>
						<p className="text-faint mt-2 flex items-center gap-1.5 font-mono text-[10.5px]">
							<AppIcon name="branch" size={10} />
							acme/web · main · worktree
						</p>
					</div>
				</div>

				<div className="wf-card wf-task" {...bind("task")}>
					<div className="flex items-center gap-3">
						<span className="wf-logo">
							<img src="/app-icon.png" alt="" width={30} height={30} />
						</span>
						<div className="min-w-0 flex-1">
							<p className="text-ink truncate text-[15px] font-medium">Fix login redirect loop</p>
							<p className="text-muted flex items-center gap-1.5 text-xs">
								{complete ? <span className="wf-on" /> : <span className="wf-pulse" />}
								{complete ? "Done · ready for review" : "3 agents running"}
							</p>
						</div>
						<span className="wf-timer">{clock(shown)}</span>
					</div>
					<div className="mt-3 flex flex-wrap gap-1.5">
						<span className="wf-tag">
							<AppIcon name="branch" size={10} />
							zuse/fix-login
						</span>
						<span className="wf-tag">worktree</span>
						<span className="wf-tag wf-tag-agents">
							{(["claude", "codex", "antigravity"] as BrandName[]).map((b) => (
								<Brand key={b} name={b} size={10} />
							))}
						</span>
					</div>
					<ol className="mt-3 grid gap-0.5">
						{TASKS.map((task, i) => {
							const state = i < shown ? "done" : i === shown ? "now" : "todo";
							return (
								<li key={task.label} className="wf-step" data-state={state}>
									<StepMark state={state} />
									<span className="flex-1 truncate">{task.label}</span>
									<span className="wf-step-time">{state === "done" ? task.time : state === "now" ? "…" : ""}</span>
									<span className="wf-agent">
										<Brand name={task.agent} size={12} />
									</span>
								</li>
							);
						})}
					</ol>
					<div className="wf-task-foot mt-3">
						<div className="wf-bar">
							<span style={{ width: `${(shown / TASKS.length) * 100}%` }} />
						</div>
						<p className="text-faint mt-2 flex justify-between font-mono text-[11px]">
							<span>
								{shown} of {TASKS.length} steps
							</span>
							<span>
								<span className="text-[#15803d] dark:text-[#4ade80]">+{Math.round((42 * shown) / TASKS.length)}</span>{" "}
								<span className="text-[#b91c1c] dark:text-[#f87171]">−{Math.round((8 * shown) / TASKS.length)}</span> · 5 files
							</span>
						</p>
					</div>
				</div>

				<div className="grid gap-4">
					<div className="wf-card" {...bind("pr")}>
						<WfLabel icon="pullRequest" meta="#482">A green pull request</WfLabel>
						<div className="mt-3 flex items-center gap-2">
							<span className="wf-pr-state" data-ready={complete || undefined}>
								<AppIcon name="pullRequest" size={11} />
								{complete ? "Ready" : "Draft"}
							</span>
							<span className="text-ink truncate text-sm font-medium">Fix redirect loop</span>
						</div>
						<p className="text-faint mt-1.5 truncate font-mono text-[11px]">
							<span className="text-[#15803d] dark:text-[#4ade80]">+42</span>{" "}
							<span className="text-[#b91c1c] dark:text-[#f87171]">−8</span> · zuse/fix-login → main
						</p>
						<ul className="wf-checks mt-3">
							{CHECKS.map((c) => (
								<li key={c.name}>
									<StepMark state={complete ? "done" : "now"} small />
									<span className="text-ink-2">{c.name}</span>
									<span className="text-faint ml-auto font-mono text-[10.5px]">{complete ? c.result : "running"}</span>
								</li>
							))}
						</ul>
						<div className="wf-merge mt-3" data-ready={complete || undefined}>
							<AppIcon name="pullRequest" size={12} />
							Squash and merge
						</div>
					</div>
					<div className="wf-card" {...bind("preview")}>
						<WfLabel icon="monitor" meta={complete ? "Live" : "Building"}>A preview of every change</WfLabel>
						<div className="wf-browser mt-3">
							<div className="wf-browser-bar">
								<span className="wf-dots" />
								<span className="wf-url">
									<svg viewBox="0 0 16 16" width="8" height="8" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
										<rect x="3.5" y="7" width="9" height="6.5" rx="1.5" />
										<path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2" />
									</svg>
									pr-482.zuse.dev/login
								</span>
							</div>
							<div className="grid gap-1.5 p-3">
								<p className="wf-notice">Your session expired. Sign in again.</p>
								<span className="wf-field">you@acme.com</span>
								<span className="wf-field">••••••••••</span>
								<span className="wf-button">Sign in</span>
							</div>
						</div>
					</div>
				</div>
			</div>
		</div>
	);
}

function clock(steps: number) {
	const sec = 14 + steps * 19;
	return `${String(Math.floor(sec / 60)).padStart(2, "0")}:${String(sec % 60).padStart(2, "0")}`;
}

function WfLabel({ icon, meta, children }: { icon: Parameters<typeof AppIcon>[0]["name"]; meta?: string; children: string }) {
	return (
		<p className="text-ink flex items-center gap-2 text-sm font-medium">
			<span className="wf-icon">
				<AppIcon name={icon} size={12} />
			</span>
			<span className="truncate">{children}</span>
			{meta && <span className="wf-meta">{meta}</span>}
		</p>
	);
}

function StepMark({ state, small }: { state: "done" | "now" | "todo"; small?: boolean }) {
	const size = small ? "size-3" : "size-4";
	if (state === "done") {
		return (
			<span className={`${size} grid flex-none place-items-center rounded-full bg-[#22c55e] text-white`}>
				<svg viewBox="0 0 16 16" width={small ? 8 : 10} height={small ? 8 : 10} fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
					<path d="m4 8.5 2.5 2.5L12 5.5" />
				</svg>
			</span>
		);
	}
	if (state === "now") {
		return (
			<svg className={`${size} flex-none animate-spin`} viewBox="0 0 16 16" aria-hidden="true">
				<circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeOpacity="0.18" strokeWidth="1.8" />
				<path d="M8 2a6 6 0 0 1 6 6" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
			</svg>
		);
	}
	return <span className={`${size} ring-line-strong flex-none rounded-full ring-1 ring-inset`} />;
}

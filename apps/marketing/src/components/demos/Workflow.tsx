import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { AppIcon, PROVIDERS, type Provider } from "./zuse-ui";

// From one prompt to a merged pull request, as a diagram: what goes in on the
// left, the task fanning out to agents in the middle, what comes out on the
// right. The middle card works through its steps on a loop; hovering any
// card lights the lines it is wired to.

const TASKS = [
	{ label: "Reproduce the redirect loop", agent: "claude" as Provider },
	{ label: "Patch the expired-session check", agent: "claude" as Provider },
	{ label: "Add regression tests", agent: "codex" as Provider },
	{ label: "Update the login copy", agent: "gemini" as Provider },
	{ label: "Verify in the browser", agent: "codex" as Provider },
	{ label: "Open pull request #482", agent: "claude" as Provider },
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

			<div className="relative grid gap-5 lg:grid-cols-[minmax(0,300px)_minmax(0,360px)_minmax(0,300px)] lg:items-center lg:justify-between">
				<div className="grid gap-4">
					<div className="wf-card" {...bind("subs")}>
						<WfLabel icon="automation">Bring your existing subscriptions</WfLabel>
						<div className="mt-3 flex gap-2">
							{(Object.keys(PROVIDERS) as Provider[]).map((p) => (
								<span key={p} className="wf-tile" title={PROVIDERS[p].label} style={{ color: PROVIDERS[p].color ?? "var(--ink)" }}>
									<AppIcon name={p} size={16} />
								</span>
							))}
						</div>
					</div>
					<div className="wf-card" {...bind("tools")}>
						<WfLabel icon="folder">Repos, skills and MCP servers</WfLabel>
						<div className="mt-3 flex flex-wrap gap-1.5">
							{["GitHub", "Linear", "Sentry", "Skills", "MCP servers"].map((name) => (
								<span key={name} className="wf-chip">
									{name}
									<span className="wf-on" />
								</span>
							))}
						</div>
					</div>
					<div className="wf-card" {...bind("prompt")}>
						<WfLabel icon="chat">Describe it anywhere</WfLabel>
						<div className="wf-input mt-3">
							<span className="truncate">Fix the login redirect loop</span>
							<span className="wf-send">
								<AppIcon name="arrowUp" size={12} />
							</span>
						</div>
					</div>
				</div>

				<div className="wf-card wf-task" {...bind("task")}>
					<div className="flex items-center gap-3">
						<span className="wf-logo">
							<img src="/app-icon.png" alt="" width={28} height={28} />
						</span>
						<div className="min-w-0">
							<p className="text-ink truncate text-[15px] font-medium">Fix login redirect loop</p>
							<p className="text-muted text-xs">Zuse · {complete ? "done" : "3 agents running"}</p>
						</div>
					</div>
					<ol className="mt-4 grid gap-0.5">
						{TASKS.map((task, i) => {
							const state = i < shown ? "done" : i === shown ? "now" : "todo";
							return (
								<li key={task.label} className="wf-step" data-state={state}>
									<StepMark state={state} />
									<span className="flex-1 truncate">{task.label}</span>
									<span className="wf-agent" style={{ color: PROVIDERS[task.agent].color ?? "var(--ink)" }}>
										<AppIcon name={task.agent} size={12} />
									</span>
								</li>
							);
						})}
					</ol>
					<div className="mt-4">
						<div className="wf-bar">
							<span style={{ width: `${(shown / TASKS.length) * 100}%` }} />
						</div>
						<p className="text-faint mt-2 font-mono text-[11px]">
							{shown} of {TASKS.length} steps done
						</p>
					</div>
				</div>

				<div className="grid gap-4">
					<div className="wf-card" {...bind("pr")}>
						<WfLabel icon="pullRequest">A green pull request</WfLabel>
						<div className="mt-3 flex items-center gap-2 text-sm">
							<span className="text-ink truncate font-medium">Fix redirect loop</span>
							<span className="text-faint ml-auto font-mono text-xs">#482</span>
						</div>
						<p className="mt-1 font-mono text-[11px]">
							<span className="text-[#15803d] dark:text-[#4ade80]">+42</span>{" "}
							<span className="text-[#b91c1c] dark:text-[#f87171]">−8</span>
							<span className="text-faint"> · zuse/fix-login → main</span>
						</p>
						<div className="mt-3 flex gap-1.5">
							{["Tests", "Browser", "CI"].map((c) => (
								<span key={c} className="wf-chip" data-ok={complete || undefined}>
									<StepMark state={complete ? "done" : "now"} small />
									{c}
								</span>
							))}
						</div>
						<div className="wf-merge mt-3" data-ready={complete || undefined}>
							<AppIcon name="pullRequest" size={12} />
							Squash and merge
						</div>
					</div>
					<div className="wf-card" {...bind("preview")}>
						<WfLabel icon="monitor">A preview of every change</WfLabel>
						<div className="wf-browser mt-3">
							<div className="wf-browser-bar">
								<span className="wf-dots" />
								<span className="font-mono">pr-482.zuse.dev</span>
							</div>
							<div className="grid gap-2 p-3">
								<p className="wf-notice">Your session expired. Sign in again.</p>
								<span className="wf-field" />
								<span className="wf-field" />
								<span className="wf-button">Sign in</span>
							</div>
						</div>
					</div>
				</div>
			</div>
		</div>
	);
}

function WfLabel({ icon, children }: { icon: Parameters<typeof AppIcon>[0]["name"]; children: string }) {
	return (
		<p className="text-ink flex items-center gap-2 text-sm font-medium">
			<span className="wf-icon">
				<AppIcon name={icon} size={12} />
			</span>
			{children}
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

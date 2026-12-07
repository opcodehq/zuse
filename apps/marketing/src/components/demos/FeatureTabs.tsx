import { type ComponentType, useEffect, useRef, useState } from "react";
import AnywhereScene from "./AnywhereScene";
import HandoffScene from "./HandoffScene";
import ParallelScene from "./ParallelScene";
import ReviewScene from "./ReviewScene";

type Feature = {
	id: string;
	Scene: ComponentType;
	/** How long the scene's story runs before the next tab starts, in ms. */
	duration: number;
};

const FEATURES: Feature[] = [
	{
		id: "parallel",
		Scene: ParallelScene,
		duration: 8000,
	},
	{
		id: "handoff",
		Scene: HandoffScene,
		duration: 9000,
	},
	{
		id: "review",
		Scene: ReviewScene,
		duration: 8500,
	},
	{
		id: "anywhere",
		Scene: AnywhereScene,
		duration: 9000,
	},
];

/**
 * The product tour: four short demos behind tabs. Plays through on its own
 * once in view; choosing a tab replays that demo and stops the auto-advance.
 */
export default function FeatureTabs({ tabs }: { tabs: { title: string; body: string }[] }) {
	const [active, setActive] = useState(0);
	const [run, setRun] = useState(0);
	const [auto, setAuto] = useState(true);
	const [visible, setVisible] = useState(false);
	const root = useRef<HTMLDivElement>(null);

	useEffect(() => {
		const el = root.current;
		if (!el) return;
		const observer = new IntersectionObserver(
			([entry]) => setVisible(entry.isIntersecting),
			{ threshold: 0.35 },
		);
		observer.observe(el);
		return () => observer.disconnect();
	}, []);

	useEffect(() => {
		if (!auto || !visible) return;
		const timer = window.setTimeout(() => {
			setActive((i) => (i + 1) % FEATURES.length);
			setRun((n) => n + 1);
		}, FEATURES[active].duration);
		return () => window.clearTimeout(timer);
	}, [active, auto, visible, run]);

	const choose = (index: number) => {
		setAuto(false);
		setActive(index);
		setRun((n) => n + 1);
	};

	const feature = FEATURES[active];
	const Scene = feature.Scene;

	return (
		<div ref={root} className="grid gap-10 lg:grid-cols-[320px_1fr] lg:items-center lg:gap-16">
			<div role="tablist" aria-label="Product features" aria-orientation="vertical" className="flex flex-col">
				{FEATURES.map((f, i) => {
					const selected = i === active;
					return (
						<button
							key={f.id}
							type="button"
							role="tab"
							id={`tab-${f.id}`}
							aria-selected={selected}
							aria-controls="feature-panel"
							onClick={() => choose(i)}
							onKeyDown={(event) => {
								if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
								event.preventDefault();
								const next = (i + (event.key === "ArrowDown" ? 1 : -1) + FEATURES.length) % FEATURES.length;
								choose(next);
								document.getElementById(`tab-${FEATURES[next].id}`)?.focus();
							}}
							tabIndex={selected ? 0 : -1}
							className="group relative py-4 pr-2 pl-6 text-left"
						>
							<span aria-hidden="true" className="bg-line-strong absolute top-0 bottom-0 left-0 w-px" />
							{selected && (
								<span aria-hidden="true" className="bg-ink absolute top-0 left-0 w-px" style={{ height: auto ? undefined : "100%" }} />
							)}
							<span className={`flex items-center gap-3 text-[17px] transition-colors ${selected ? "text-ink" : "text-muted group-hover:text-ink"}`}>
								{tabs[i].title}
							</span>
							<span
								className={`grid transition-[grid-template-rows,opacity] duration-300 ${
									selected ? "grid-rows-[1fr] opacity-100" : "grid-rows-[0fr] opacity-0"
								}`}
							>
								<span className="overflow-hidden">
									<span className="text-muted block pt-2 text-[15px] leading-relaxed">{tabs[i].body}</span>
								</span>
							</span>
							{selected && auto && (
								<span
									key={`${run}-${visible}`}
									aria-hidden="true"
									className="feature-progress bg-ink absolute top-0 left-0 w-px"
									style={{
										animationDuration: `${f.duration}ms`,
										animationPlayState: visible ? "running" : "paused",
									}}
								/>
							)}
						</button>
					);
				})}
			</div>
			<div
				id="feature-panel"
				role="tabpanel"
				aria-labelledby={`tab-${feature.id}`}
				className="tint-tile"
			>
				<Scene key={`${feature.id}-${run}`} />
			</div>
		</div>
	);
}

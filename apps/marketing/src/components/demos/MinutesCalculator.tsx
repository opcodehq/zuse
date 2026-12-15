import { useState } from "react";
import { MAX_TIERS } from "@/lib/pricing";

// How many machine minutes a month a workload uses, and which plan covers it.
// One machine minute is a minute of a 1 vCPU / 4 GB computer; a Standard
// computer uses 4 per awake minute and a Large one 8. Asleep is free.

const SIZES = [
	{ id: "standard", label: "Standard", spec: "4 vCPU / 16 GB", rate: 4 },
	{ id: "large", label: "Large", spec: "8 vCPU / 32 GB", rate: 8 },
] as const;

const PLANS = [
	{ name: "Cloud", minutes: 9_600, price: 20 },
	...MAX_TIERS.map(({ name, hours, price }) => ({ name, minutes: hours * 60, price })),
];

/** Overage is billed at the plan's own rate: $0.50 per Standard hour. */
const OVERAGE_PER_MINUTE = 20 / 9_600;

export function bestMonthlyPlan(minutes: number) {
	// Prefer more included time on ties, and avoid exceeding the default overage cap.
	const options = PLANS.map((p) => {
		const over = Math.max(0, minutes - p.minutes);
		return { ...p, over, total: p.price + over * OVERAGE_PER_MINUTE };
	});
	return options.reduce((a, b) => (b.total <= a.total || a.over * OVERAGE_PER_MINUTE > 25 ? b : a));
}

/** Every visible string. `{v}`, `{included}` and `{over}` are filled in. */
export interface MinutesCalculatorCopy {
	agents: string;
	hours: string;
	hoursValue: string;
	size: string;
	assumption: string;
	estimate: string;
	unit: string;
	bestFit: string;
	perMonth: string;
	overage: string;
	fits: string;
	/** BCP 47 tag for number formatting. */
	numberLocale: string;
}

export const MINUTES_CALCULATOR_EN: MinutesCalculatorCopy = {
	agents: "Agents awake at once",
	hours: "Awake hours per agent, per workday",
	hoursValue: "{v} h",
	size: "Computer size",
	assumption: "Assumes 22 workdays a month. Sleeping computers use no vCPU-hours.",
	estimate: "You'd use about",
	unit: "vCPU-hours a month",
	bestFit: "Best fit",
	perMonth: " / month",
	overage: "Includes {included} vCPU-hours, plus {over} pay-as-you-go at the same rate.",
	fits: "Fits inside the {included} included vCPU-hours.",
	numberLocale: "en",
};

const fill = (template: string, values: Record<string, string>) =>
	template.replace(/\{(\w+)\}/g, (match, key: string) => values[key] ?? match);

export default function MinutesCalculator({ copy = MINUTES_CALCULATOR_EN }: { copy?: MinutesCalculatorCopy }) {
	const n = (value: number) => value.toLocaleString(copy.numberLocale);
	const [agents, setAgents] = useState(3);
	const [hours, setHours] = useState(2);
	const [size, setSize] = useState<(typeof SIZES)[number]["id"]>("standard");
	const rate = SIZES.find((s) => s.id === size)!.rate;
	const minutes = Math.round(agents * hours * 60 * rate * 22);

	const best = bestMonthlyPlan(minutes);

	return (
		<div className="bg-surface ring-line grid overflow-hidden rounded-2xl shadow-sm ring-1 md:grid-cols-[1.1fr_1fr]">
			<div className="grid gap-7 p-6 md:p-8">
				<Slider label={copy.agents} value={agents} min={1} max={10} onChange={setAgents} format={(v) => `${v}`} />
				<Slider label={copy.hours} value={hours} min={0.5} max={8} step={0.5} onChange={setHours} format={(v) => fill(copy.hoursValue, { v: String(v) })} />
				<fieldset>
					<legend className="text-ink-2 text-sm">{copy.size}</legend>
					<div className="mt-3 flex gap-2">
						{SIZES.map((s) => (
							<button
								key={s.id}
								type="button"
								aria-pressed={s.id === size}
								onClick={() => setSize(s.id)}
								className={`flex-1 rounded-xl px-4 py-3 text-left transition-colors ${
									s.id === size ? "bg-ink text-bg" : "bg-bg-subtle text-ink-2 hover:text-ink"
								}`}
							>
								<span className="block text-sm font-medium">{s.label}</span>
								<span className="block font-mono text-[11px] opacity-70">{s.spec}</span>
							</button>
						))}
					</div>
				</fieldset>
				<p className="text-muted text-xs">{copy.assumption}</p>
			</div>
			<div className="tint-tile !rounded-none grid content-between gap-8 p-6 md:p-8">
				<div>
					<p className="text-ink-2 text-sm">{copy.estimate}</p>
					<p className="text-ink mt-1 text-5xl font-medium tracking-tight tabular-nums">
						{n(minutes / 60)}
					</p>
					<p className="text-ink-2 text-sm">{copy.unit}</p>
				</div>
				<div>
					<p className="text-ink-2 text-sm">{copy.bestFit}</p>
					<p className="text-ink mt-1 text-3xl font-medium tracking-tight">
						{best.name} · ${best.total.toFixed(best.over ? 2 : 0)}
						<span className="text-ink-2 text-base font-normal">{copy.perMonth}</span>
					</p>
					<p className="text-ink-2 mt-2 text-sm">
						{best.over
							? fill(copy.overage, { included: n(best.minutes / 60), over: n(best.over / 60) })
							: fill(copy.fits, { included: n(best.minutes / 60) })}
					</p>
				</div>
			</div>
		</div>
	);
}

function Slider({
	label,
	value,
	min,
	max,
	step = 1,
	onChange,
	format,
}: {
	label: string;
	value: number;
	min: number;
	max: number;
	step?: number;
	onChange: (v: number) => void;
	format: (v: number) => string;
}) {
	return (
		<label className="grid gap-3">
			<span className="flex items-baseline justify-between gap-4">
				<span className="text-ink-2 text-sm">{label}</span>
				<span className="text-ink font-mono text-sm tabular-nums">{format(value)}</span>
			</span>
			<input
				type="range"
				min={min}
				max={max}
				step={step}
				value={value}
				onChange={(e) => onChange(Number(e.target.value))}
				className="range"
			/>
		</label>
	);
}

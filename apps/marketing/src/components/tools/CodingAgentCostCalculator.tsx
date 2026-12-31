import { useId, useMemo, useState } from "react";
import { calculateAgentCosts, MAX_TEAM_SIZE, type BillingCycle, type SelectedPlan } from "@/lib/coding-agent-cost";
import { CODING_AGENT_VENDORS } from "@/lib/coding-agent-pricing";

const inputClass =
	"border-line bg-bg text-ink focus:border-ink w-full rounded-lg border px-3 py-2 text-[15px] outline-none transition-colors";
const labelClass = "text-ink block text-sm font-medium";

function formatUsd(amount: number): string {
	return new Intl.NumberFormat("en-US", {
		style: "currency",
		currency: "USD",
		maximumFractionDigits: amount % 1 === 0 ? 0 : 2,
	}).format(amount);
}

const DEFAULT_PLANS: Record<string, string> = {
	claude: "claude-team-standard",
	"chatgpt-codex": "chatgpt-business-standard",
	"github-copilot": "copilot-business",
	"grok-build": "grok-premium",
	devin: "devin-teams",
	zuse: "zuse-cloud",
};

const TEAM_PRESETS = [
	{ label: "Solo (1)", value: 1 },
	{ label: "Small (5)", value: 5 },
	{ label: "Growth (15)", value: 15 },
	{ label: "Org (50)", value: 50 },
];

export function CodingAgentCostCalculator() {
	const id = useId();
	const [teamSize, setTeamSize] = useState(5);
	const [billingCycle, setBillingCycle] = useState<BillingCycle>("monthly");
	const [enabled, setEnabled] = useState<Record<string, boolean>>({
		claude: true,
		"chatgpt-codex": false,
		"github-copilot": false,
		"grok-build": false,
		devin: false,
		zuse: true,
	});
	const [planByVendor, setPlanByVendor] = useState<Record<string, string>>(DEFAULT_PLANS);

	const selections = useMemo<SelectedPlan[]>(
		() =>
			CODING_AGENT_VENDORS.filter((v) => enabled[v.id]).map((v) => ({
				vendorId: v.id,
				planId: planByVendor[v.id] ?? v.plans[0].id,
			})),
		[enabled, planByVendor],
	);

	const estimate = useMemo(
		() => calculateAgentCosts(teamSize, billingCycle, selections),
		[teamSize, billingCycle, selections],
	);

	return (
		<div className="border-line bg-bg-subtle grid gap-6 rounded-2xl border p-4 md:grid-cols-[minmax(0,5fr)_minmax(0,7fr)] md:p-6">
			<form className="flex flex-col gap-5" onSubmit={(e) => e.preventDefault()} aria-label="Team and plan options">
				<div>
					<label htmlFor={`${id}-seats`} className={labelClass}>
						Team size (developers)
					</label>
					<input
						id={`${id}-seats`}
						type="number"
						min={1}
						max={MAX_TEAM_SIZE}
						className={`${inputClass} mt-2`}
						value={teamSize}
						onChange={(e) => setTeamSize(Number(e.target.value))}
					/>
					<div className="mt-2 flex flex-wrap gap-1.5">
						{TEAM_PRESETS.map((preset) => (
							<button
								key={preset.value}
								type="button"
								onClick={() => setTeamSize(preset.value)}
								className={`rounded-md border px-2.5 py-1 text-xs transition-colors ${
									teamSize === preset.value
										? "border-ink bg-bg text-ink font-medium"
										: "border-line text-muted hover:text-ink"
								}`}
							>
								{preset.label}
							</button>
						))}
					</div>
				</div>

				<fieldset>
					<legend className={labelClass}>Billing cycle</legend>
					<div className="border-line bg-bg mt-2 inline-flex rounded-lg border p-0.5">
						{(
							[
								{ value: "monthly", label: "Monthly list price" },
								{ value: "annual", label: "Annual (where offered)" },
							] as { value: BillingCycle; label: string }[]
						).map((opt) => (
							<button
								key={opt.value}
								type="button"
								aria-pressed={billingCycle === opt.value}
								onClick={() => setBillingCycle(opt.value)}
								className="text-muted hover:text-ink aria-pressed:bg-bg-subtle aria-pressed:text-ink rounded-md px-3 py-1.5 text-sm transition-colors"
							>
								{opt.label}
							</button>
						))}
					</div>
				</fieldset>

				<fieldset className="flex flex-col gap-3">
					<legend className={labelClass}>Tools and plans</legend>
					{CODING_AGENT_VENDORS.map((vendor) => {
						const isOn = Boolean(enabled[vendor.id]);
						const selectedPlanId = planByVendor[vendor.id] ?? vendor.plans[0].id;
						return (
							<div key={vendor.id} className="border-line bg-bg rounded-xl border p-3">
								<label className="text-ink flex cursor-pointer items-center justify-between gap-2 text-sm font-medium">
									<span className="flex items-center gap-2.5">
										<input
											type="checkbox"
											checked={isOn}
											onChange={(e) => setEnabled((prev) => ({ ...prev, [vendor.id]: e.target.checked }))}
											className="accent-ink size-4"
										/>
										{vendor.name}
									</span>
									<a
										href={vendor.pricingUrl}
										target="_blank"
										rel="noopener noreferrer"
										className="text-muted hover:text-ink text-xs font-normal underline underline-offset-4"
									>
										Pricing
									</a>
								</label>
								{isOn && (
									<div className="mt-2.5">
										<select
											aria-label={`${vendor.name} plan`}
											className={inputClass}
											value={selectedPlanId}
											onChange={(e) => setPlanByVendor((prev) => ({ ...prev, [vendor.id]: e.target.value }))}
										>
											{vendor.plans.map((plan) => (
												<option key={plan.id} value={plan.id}>
													{plan.name} — {formatUsd(plan.monthlyUsd)}/mo
													{plan.billingModel === "flat-team" ? " flat" : "/seat"}
												</option>
											))}
										</select>
									</div>
								)}
							</div>
						);
					})}
				</fieldset>
			</form>

			<div className="flex min-w-0 flex-col gap-4">
				<div className="grid gap-3 sm:grid-cols-3">
					<div className="border-line bg-surface rounded-xl border p-4">
						<p className="text-muted text-xs uppercase tracking-wide">Team / month</p>
						<p className="text-ink mt-1 text-3xl font-medium tabular-nums" aria-live="polite">
							{formatUsd(estimate.totalMonthlyUsd)}
						</p>
					</div>
					<div className="border-line bg-surface rounded-xl border p-4">
						<p className="text-muted text-xs uppercase tracking-wide">Per developer / mo</p>
						<p className="text-ink mt-1 text-3xl font-medium tabular-nums">
							{formatUsd(estimate.perDeveloperMonthlyUsd)}
						</p>
					</div>
					<div className="border-line bg-surface rounded-xl border p-4">
						<p className="text-muted text-xs uppercase tracking-wide">Team / year</p>
						<p className="text-ink mt-1 text-3xl font-medium tabular-nums">
							{formatUsd(estimate.totalAnnualUsd)}
						</p>
					</div>
				</div>

				<div className="border-line bg-surface overflow-hidden rounded-xl border">
					<div className="border-line border-b px-4 py-2.5">
						<h3 className="text-ink text-[15px] font-medium">
							Subscription breakdown ({estimate.teamSize} developer{estimate.teamSize === 1 ? "" : "s"})
						</h3>
						<p className="text-muted text-[13px]">
							Published subscription list prices in USD before taxes. Usage overages, API tokens and credit top-ups are not included.
						</p>
					</div>

					{estimate.items.length === 0 ? (
						<p className="text-muted px-4 py-6 text-sm">Select at least one tool on the left to estimate monthly subscription cost.</p>
					) : (
						<div className="overflow-x-auto">
							<table className="w-full text-left text-sm">
								<thead className="border-line text-muted border-b text-xs">
									<tr>
										<th className="px-4 py-2.5 font-medium">Tool &amp; plan</th>
										<th className="px-4 py-2.5 font-medium">List rate</th>
										<th className="px-4 py-2.5 text-right font-medium">Team / mo</th>
									</tr>
								</thead>
								<tbody className="divide-line divide-y">
									{estimate.items.map((item) => (
										<tr key={item.plan.id}>
											<td className="px-4 py-3 align-top">
												<div className="text-ink font-medium">
													{item.vendor.name} · {item.plan.name}
												</div>
												<p className="text-muted mt-0.5 text-xs">{item.plan.note}</p>
												{item.warnings.map((w) => (
													<p key={w} className="mt-1 text-xs text-amber-700 dark:text-amber-300">
														{w}
													</p>
												))}
											</td>
											<td className="text-ink-2 whitespace-nowrap px-4 py-3 align-top tabular-nums">
												{formatUsd(item.unitMonthlyUsd)}
												{item.plan.billingModel === "flat-team" ? "/mo flat" : "/seat/mo"}
												{item.usedAnnualRate && <span className="text-muted block text-[11px]">annual rate</span>}
											</td>
											<td className="text-ink whitespace-nowrap px-4 py-3 text-right align-top font-medium tabular-nums">
												{formatUsd(item.teamMonthlyUsd)}
											</td>
										</tr>
									))}
								</tbody>
							</table>
						</div>
					)}
				</div>

				<p className="text-muted text-[13px]">
					All calculations run locally in your browser. Confirm current terms on each vendor&apos;s official pricing page before budgeting.
				</p>
			</div>
		</div>
	);
}

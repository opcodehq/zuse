import { CalendarDays, Check } from "lucide-react";
import { Button } from "@/components/button";
import { PageMasthead } from "@/components/page-masthead";
import { PricingStructuredData } from "@/components/seo/pricing-structured-data";
import type { PricingCopy } from "@/lib/copy/pricing";

/** The /pricing page body, shared by the English and translated routes. */
export function PricingView({
	copy,
	path = "/pricing",
}: {
	copy: PricingCopy;
	/** Page path, for the structured data URL. */
	path?: string;
}) {
	const { plans, costs, columns, comparison } = copy;
	return (
		<main>
			<PricingStructuredData path={path} breadcrumb={copy.breadcrumb} />
			<PageMasthead
				eyebrow={copy.eyebrow}
				title={
					<>
						{copy.titleLine}
						<br />
						<span className="heading-accent text-primary">
							{copy.titleAccent}
						</span>
					</>
				}
				description={copy.description}
				artwork="handoff"
			/>
			<div className="grid md:grid-cols-3">
				{plans.map((plan) => (
					<section
						key={plan.name}
						className={
							plan.featured
								? "pricing-card flex flex-col bg-primary/5"
								: "pricing-card flex flex-col"
						}
					>
						<div className="flex min-h-6 items-center justify-between gap-3">
							<p className="editorial-label">{plan.audience}</p>
							{plan.featured ? (
								<span className="rounded-full bg-primary px-2.5 py-1 font-mono text-[10px] font-semibold uppercase tracking-wide text-primary-foreground">
									{copy.badge}
								</span>
							) : null}
						</div>
						<h2 className="mt-4 text-3xl">{plan.name}</h2>
						<p
							className={
								plan.featured
									? "mt-6 font-mono text-5xl tracking-tight text-primary"
									: "mt-6 font-mono text-5xl tracking-tight"
							}
						>
							{plan.price}
						</p>
						<p className="mt-2 font-mono text-xs text-muted-foreground">
							{plan.period}
						</p>
						<ul className="my-8 space-y-4 text-sm">
							{plan.features.map((feature) => (
								<li key={feature} className="flex gap-2">
									<Check size={15} className="mt-1 shrink-0 text-primary" />
									{feature}
								</li>
							))}
						</ul>
						<div className="mt-auto">
							<Button text={plan.cta} containerClassName="min-w-0 w-full" />
							<p className="mt-3 text-center font-mono text-[11px] text-muted-foreground">
								{plan.note}
							</p>
						</div>
					</section>
				))}
			</div>
			<section className="flex flex-col gap-6 border-b border-dotted border-border px-5 py-10 md:flex-row md:items-center md:justify-between md:px-16">
				<div>
					<p className="editorial-label">{copy.enterpriseEyebrow}</p>
					<h2 className="mt-3 text-3xl">{copy.enterpriseTitle}</h2>
					<p className="mt-2 text-muted-foreground">{copy.enterpriseBody}</p>
				</div>
				<Button
					text={copy.enterpriseCta}
					href="https://cal.com/swaraj/15min"
					icon={<CalendarDays size={16} />}
					containerClassName="min-w-0 w-full shrink-0 md:w-auto md:min-w-52"
				/>
			</section>
			<section className="px-5 py-16 md:px-16">
				<h2 className="text-3xl">{copy.costsTitle}</h2>
				<div className="mt-8 grid gap-4 md:grid-cols-3">
					{costs.map((cost) => (
						<div
							key={cost.title}
							className="rounded-lg border border-dotted border-border p-6"
						>
							<p className="font-mono text-2xl tracking-tight text-primary">
								{cost.title}
							</p>
							<p className="mt-3 text-sm leading-relaxed text-muted-foreground">
								{cost.body}
							</p>
						</div>
					))}
				</div>
				<p className="mt-8 max-w-3xl text-sm leading-relaxed text-muted-foreground">
					{copy.minuteNote}
				</p>
				<div className="mt-12 overflow-x-auto">
					<table className="w-full text-left text-xs md:text-sm">
						<thead>
							<tr className="border-b border-dotted border-border font-mono text-xs uppercase text-muted-foreground">
								<th className="py-3 pr-2 font-medium md:pr-4">
									<span className="sr-only">{copy.planLabel}</span>
								</th>
								{columns.map((column, index) => (
									<th
										key={column}
										className={
											index === 1
												? "py-3 pr-2 font-medium md:pr-4 text-primary"
												: "py-3 pr-2 font-medium md:pr-4"
										}
									>
										{column}
									</th>
								))}
							</tr>
						</thead>
						<tbody>
							{comparison.map(([label, ...values]) => (
								<tr key={label} className="border-b border-dotted border-border">
									<th className="py-3 pr-2 font-normal text-muted-foreground md:pr-4">
										{label}
									</th>
									{values.map((value, index) => (
										<td
											key={columns[index]}
											className="py-3 pr-2 font-mono text-[11px] md:pr-4 md:text-xs"
										>
											{value}
										</td>
									))}
								</tr>
							))}
						</tbody>
					</table>
				</div>
			</section>
		</main>
	);
}

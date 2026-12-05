"use client";
// The desktop's compact model picker: a provider rail, a searchable list with
// favorites and provider groups, and a detail card for the focused model.
import { HugeiconsIcon } from "@hugeicons/react";
import {
	useWebsiteMessages,
	type WebsiteMessage,
} from "@zuse/i18n/website/react";
import { Search01Icon, Tick02Icon } from "@zuse/icons/solid-rounded";
import { useMemo, useState } from "react";
import { cn } from "@/lib/utils";
import {
	type DemoModel,
	MODELS,
	PROVIDER_ORDER,
	PROVIDERS,
	type Provider,
	REASONING_LEVELS,
	type Reasoning,
} from "./demo-data";
import { DesktopIcon, ProviderLogo } from "./demo-primitives";

export function reasoningLabel(value: Reasoning, t: WebsiteMessage) {
	return t(
		value === "low"
			? "demo:reasoning_low"
			: value === "medium"
				? "demo:reasoning_medium"
				: value === "high"
					? "demo:reasoning_high"
					: "demo:reasoning_extra_high",
	);
}

export function DemoModelPicker({
	activeId,
	defaultId,
	favorites,
	reasoning,
	onReasoningChange,
	onToggleFavorite,
	onSetDefault,
	onSelect,
}: {
	activeId: string;
	defaultId: string;
	favorites: readonly string[];
	reasoning: Reasoning;
	onReasoningChange: (value: Reasoning) => void;
	onToggleFavorite: (id: string) => void;
	onSetDefault: (id: string) => void;
	onSelect: (model: DemoModel) => void;
}) {
	const { message: t } = useWebsiteMessages();
	const [scope, setScope] = useState<Provider | "all">("all");
	const [query, setQuery] = useState("");
	const [focusedId, setFocusedId] = useState(activeId);
	const focused = MODELS.find((m) => m.id === focusedId) ?? MODELS[0];

	const visible = useMemo(() => {
		const q = query.trim().toLowerCase();
		return MODELS.filter(
			(m) =>
				(scope === "all" || m.provider === scope) &&
				(q.length === 0 ||
					m.label.toLowerCase().includes(q) ||
					PROVIDERS[m.provider].label.toLowerCase().includes(q)),
		);
	}, [query, scope]);
	const favoriteModels =
		scope === "all" && query.trim().length === 0
			? MODELS.filter((m) => favorites.includes(m.id))
			: [];
	const groups = PROVIDER_ORDER.map((provider) => ({
		provider,
		models: visible.filter((m) => m.provider === provider),
	})).filter((g) => g.models.length > 0);

	const row = (model: DemoModel, key: string) => (
		<button
			key={key}
			type="button"
			aria-current={model.id === activeId || undefined}
			onMouseEnter={() => setFocusedId(model.id)}
			onFocus={() => setFocusedId(model.id)}
			onClick={() => onSelect(model)}
			className={cn(
				"flex h-8 w-full items-center gap-2.5 rounded-lg px-2 text-left text-[13px] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary",
				model.id === activeId
					? "bg-primary/15 text-foreground"
					: "text-foreground/90 hover:bg-foreground/[0.06]",
			)}
		>
			<ProviderLogo provider={model.provider} size={15} />
			<span className="min-w-0 flex-1 truncate font-medium">{model.label}</span>
			{model.id === defaultId ? (
				<span className="shrink-0 text-[11px] text-muted-foreground">
					{t("demo:default")}
				</span>
			) : null}
			{model.id === activeId ? (
				<HugeiconsIcon
					icon={Tick02Icon}
					size={14}
					className="shrink-0 text-primary"
				/>
			) : null}
		</button>
	);

	return (
		<div className="absolute right-0 bottom-12 z-50 flex items-end gap-2">
			<DetailCard
				model={focused}
				isDefault={focused.id === defaultId}
				isFavorite={favorites.includes(focused.id)}
				reasoning={reasoning}
				onReasoningChange={onReasoningChange}
				onToggleFavorite={() => onToggleFavorite(focused.id)}
				onSetDefault={() => onSetDefault(focused.id)}
				className="hidden md:flex"
			/>
			<div
				role="dialog"
				aria-label={t("demo:choose_a_model")}
				className="flex h-[340px] w-[min(310px,calc(100vw-3rem))] overflow-hidden rounded-xl border border-border bg-[var(--popover)] text-foreground shadow-xl"
			>
				<div
					role="tablist"
					aria-label={t("demo:model_provider")}
					className="flex w-10 shrink-0 flex-col items-center gap-1 border-r border-border/60 py-2"
				>
					<button
						type="button"
						role="tab"
						aria-selected={scope === "all"}
						aria-label={t("demo:all_models")}
						className={cn(
							"flex size-7 items-center justify-center rounded-md text-[11px] font-semibold focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary",
							scope === "all"
								? "bg-foreground/10 text-foreground"
								: "text-muted-foreground hover:bg-foreground/5 hover:text-foreground",
						)}
						onClick={() => setScope("all")}
					>
						{t("demo:all")}
					</button>
					{PROVIDER_ORDER.map((provider) => (
						<button
							key={provider}
							type="button"
							role="tab"
							aria-selected={scope === provider}
							aria-label={t("demo:models", {
								value0: PROVIDERS[provider].label,
							})}
							title={PROVIDERS[provider].label}
							className={cn(
								"flex size-7 items-center justify-center rounded-md focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary",
								scope === provider ? "bg-foreground/10" : "hover:bg-foreground/5",
							)}
							onClick={() => setScope(provider)}
						>
							<ProviderLogo provider={provider} size={16} />
						</button>
					))}
				</div>
				<div className="flex min-w-0 flex-1 flex-col">
					<div className="p-2">
						<label className="flex h-8 items-center gap-2 rounded-lg bg-background px-2.5 focus-within:ring-2 focus-within:ring-primary/30">
							<HugeiconsIcon
								icon={Search01Icon}
								size={14}
								className="text-muted-foreground"
							/>
							<span className="sr-only">{t("demo:search_models")}</span>
							<input
								type="search"
								value={query}
								onChange={(event) => setQuery(event.target.value)}
								placeholder={t("demo:search_models")}
								className="min-w-0 flex-1 bg-transparent text-xs outline-none placeholder:text-muted-foreground/70"
							/>
						</label>
					</div>
					<div className="zuse-demo-scroll min-h-0 flex-1 overflow-y-auto px-1.5 pb-2">
						{favoriteModels.length > 0 ? (
							<div className="pb-1">
								<GroupLabel
									icon={<DesktopIcon name="bookmark" size={13} />}
									label={t("demo:favorites")}
								/>
								{favoriteModels.map((m) => row(m, `fav-${m.id}`))}
							</div>
						) : null}
						{groups.map((group) => (
							<div
								key={group.provider}
								className="border-t border-border/50 pt-1 pb-1 first:border-t-0"
							>
								<GroupLabel
									icon={<ProviderLogo provider={group.provider} size={13} />}
									label={PROVIDERS[group.provider].label}
								/>
								{group.models.map((m) => row(m, m.id))}
							</div>
						))}
						{groups.length === 0 ? (
							<div className="px-3 py-8 text-center text-xs text-muted-foreground">
								{t("demo:no_models_match")}
							</div>
						) : null}
					</div>
					<div className="border-t border-border/60 px-3 py-2 md:hidden">
						<ReasoningSlider value={reasoning} onChange={onReasoningChange} />
					</div>
				</div>
			</div>
		</div>
	);
}

function GroupLabel({ icon, label }: { icon: React.ReactNode; label: string }) {
	return (
		<div className="flex h-7 items-center gap-2 px-2 text-[11px] font-medium text-muted-foreground">
			{icon}
			<span>{label}</span>
		</div>
	);
}

function DetailCard({
	model,
	isDefault,
	isFavorite,
	reasoning,
	onReasoningChange,
	onToggleFavorite,
	onSetDefault,
	className,
}: {
	model: DemoModel;
	isDefault: boolean;
	isFavorite: boolean;
	reasoning: Reasoning;
	onReasoningChange: (value: Reasoning) => void;
	onToggleFavorite: () => void;
	onSetDefault: () => void;
	className?: string;
}) {
	const { message: t } = useWebsiteMessages();
	const actions = [
		{
			icon: "bolt" as const,
			label: t("demo:fast_mode"),
			active: !!model.fast,
			onClick: undefined,
		},
		{
			icon: "bookmark" as const,
			label: t("demo:favorite"),
			active: isFavorite,
			onClick: onToggleFavorite,
		},
		{
			icon: "flag" as const,
			label: t("demo:set_as_default"),
			active: isDefault,
			onClick: onSetDefault,
		},
	];
	return (
		<div
			className={cn(
				"w-[220px] flex-col gap-3 overflow-hidden rounded-xl border border-border bg-[var(--popover)] p-3 text-foreground shadow-xl",
				className,
			)}
		>
			<div className="flex items-center gap-2">
				<ProviderLogo provider={model.provider} size={16} />
				<span className="truncate text-[13px] font-semibold">{model.label}</span>
				<span className="truncate text-[12px] text-muted-foreground">
					{PROVIDERS[model.provider].label}
				</span>
			</div>
			<ReasoningSlider value={reasoning} onChange={onReasoningChange} />
			<div className="flex items-center gap-1">
				{actions.map((action) => (
					<button
						key={action.icon}
						type="button"
						aria-label={action.label}
						aria-pressed={action.active}
						title={action.label}
						onClick={action.onClick}
						className={cn(
							"flex size-8 items-center justify-center rounded-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary",
							action.active
								? "bg-primary/15 text-primary"
								: "text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground",
						)}
					>
						<DesktopIcon name={action.icon} size={15} />
					</button>
				))}
			</div>
		</div>
	);
}

function ReasoningSlider({
	value,
	onChange,
}: {
	value: Reasoning;
	onChange: (value: Reasoning) => void;
}) {
	const { message: t } = useWebsiteMessages();
	const index = REASONING_LEVELS.indexOf(value);
	const percent = (index / (REASONING_LEVELS.length - 1)) * 100;
	return (
		<div>
			<div className="mb-1.5 flex items-center justify-between text-[12px]">
				<span className="text-muted-foreground">{t("demo:reasoning")}</span>
				<span className="font-medium">{reasoningLabel(value, t)}</span>
			</div>
			<div className="relative flex h-6 items-center">
				<div
					aria-hidden
					className="pointer-events-none absolute inset-x-0 h-5 overflow-hidden rounded-full bg-foreground/[0.06]"
				>
					<div
						className="zuse-dither-fill h-full rounded-full transition-[width] duration-150"
						style={{ width: `calc(${percent}% + ${index === 0 ? 20 : 10}px)` }}
					/>
				</div>
				<input
					type="range"
					aria-label={t("demo:reasoning")}
					aria-valuetext={reasoningLabel(value, t)}
					min={0}
					max={REASONING_LEVELS.length - 1}
					step={1}
					value={index}
					onChange={(event) =>
						onChange(REASONING_LEVELS[Number(event.target.value)])
					}
					className="relative h-6 w-full cursor-pointer appearance-none bg-transparent outline-none focus-visible:rounded-full focus-visible:ring-2 focus-visible:ring-primary [&::-moz-range-thumb]:h-3.5 [&::-moz-range-thumb]:w-5 [&::-moz-range-thumb]:rounded-full [&::-moz-range-thumb]:border-0 [&::-moz-range-thumb]:bg-white [&::-webkit-slider-thumb]:h-3.5 [&::-webkit-slider-thumb]:w-5 [&::-webkit-slider-thumb]:appearance-none [&::-webkit-slider-thumb]:rounded-full [&::-webkit-slider-thumb]:bg-white [&::-webkit-slider-thumb]:shadow"
				/>
			</div>
		</div>
	);
}

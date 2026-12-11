"use client";
import { Popover } from "@base-ui/react/popover";
import { HugeiconsIcon } from "@hugeicons/react";
import { DitherAvatar } from "./dither";
import { ArrowDown01Icon, Tick02Icon } from "@hugeicons/core-free-icons";
import { type ReactNode, useId, useState } from "react";
import { cn } from "@/lib/utils";
import { PROVIDERS, type Provider } from "./demo-data";
import { DESKTOP_ICONS, type DesktopIconName } from "./desktop-icons";

export type MenuName =
	| "project"
	| "environment"
	| "source"
	| "model"
	| "import"
	| "access"
	| "worktree"
	| "add";

/** The desktop app's own glyphs (pixel icons, access marks, provider logos). */
export function DesktopIcon({
	name,
	size = 16,
	className,
	style,
}: {
	name: DesktopIconName;
	size?: number;
	className?: string;
	style?: React.CSSProperties;
}) {
	// Unique gradient ids per instance, so a hidden copy can't blank the others.
	const suffix = useId().replace(/[^a-zA-Z0-9_-]/g, "");
	// The glyphs are drawn on a 16-pixel grid; between 13 and 17px they snap
	// to 16 so each pixel of the dither lands on a whole screen pixel.
	const px = size >= 13 && size <= 17 ? 16 : size;
	const html = DESKTOP_ICONS[name]
		.replace(/id="([^"]+)"/g, `id="$1-${suffix}"`)
		.replace(/url\(#([^)]+)\)/g, `url(#$1-${suffix})`);
	return (
		<span
			aria-hidden
			className={cn("inline-flex shrink-0 items-center justify-center [&>svg]:block", className)}
			style={{ width: px, height: px, ...style }}
			// Static, repository-owned SVG markup generated from the app's assets.
			// biome-ignore lint/security/noDangerouslySetInnerHtml: trusted constant
			dangerouslySetInnerHTML={{ __html: html }}
		/>
	);
}

export function ProviderLogo({
	provider,
	size = 14,
	className,
}: {
	provider: Provider;
	size?: number;
	className?: string;
}) {
	const meta = PROVIDERS[provider];
	return (
		<DesktopIcon
			name={meta.icon}
			size={size}
			className={cn(!meta.color && "text-foreground/85", className)}
			style={meta.color ? { color: meta.color } : undefined}
		/>
	);
}

export function ProjectAvatar({
	name,
	size = 16,
	active = false,
}: {
	name: string;
	size?: number;
	active?: boolean;
}) {
	return (
		<span
			className={cn(
				"grid shrink-0 place-items-center rounded-[4px] bg-card/75 ring-1 ring-border/55",
				active && "bg-primary/10 ring-primary/25",
			)}
			style={{ width: size, height: size }}
		>
			<DitherAvatar
				name={name}
				size={Math.round(size * 0.7)}
				hue={active ? 78 : undefined}
			/>
		</span>
	);
}

export function TrafficLights({ className }: { className?: string }) {
	return (
		<span aria-hidden className={cn("flex items-center gap-2", className)}>
			<span className="size-3 rounded-full bg-[#ff5f57] ring-1 ring-black/10" />
			<span className="size-3 rounded-full bg-[#febc2e] ring-1 ring-black/10" />
			<span className="size-3 rounded-full bg-[#28c840] ring-1 ring-black/10" />
		</span>
	);
}

export function MenuPanel({
	children,
	side,
	className,
	anchorId,
}: {
	children: ReactNode;
	side: "left" | "right";
	className?: string;
	anchorId: MenuName;
}) {
	const [host, setHost] = useState<HTMLSpanElement | null>(null);
	const boundary = host?.closest("[data-zuse-demo]");
	const anchor = boundary?.querySelector<HTMLElement>(
		`[data-demo-menu-trigger="${anchorId}"]`,
	);
	return (
		// Out of flow, so an open menu never becomes an extra item in the
		// toolbar's flex row and shifts the buttons around it.
		<span ref={setHost} className="absolute top-0 left-0 size-0">
			<Popover.Root open={!!anchor}>
				<Popover.Portal container={host}>
					<Popover.Positioner
						anchor={anchor}
						side="top"
						align={side === "right" ? "end" : "start"}
						sideOffset={6}
						collisionBoundary={boundary ?? undefined}
						collisionPadding={8}
						className="z-50"
					>
						<Popover.Popup
							initialFocus={false}
							finalFocus={false}
							className={cn(
								"max-w-[var(--available-width)] rounded-[10px] border border-border bg-[var(--popover)] p-1 text-foreground shadow-xl outline-none",
								className,
							)}
						>
							{children}
						</Popover.Popup>
					</Popover.Positioner>
				</Popover.Portal>
			</Popover.Root>
		</span>
	);
}

/** A menu row: icon, label (and description), optional meta, and a
 * checkmark on the right when selected. */
export function MenuRow({
	children,
	icon,
	selected,
	meta,
	description,
	onClick,
}: {
	children: ReactNode;
	icon: ReactNode;
	/** Set for rows that are a choice; omitted for plain actions. */
	selected?: boolean;
	meta?: string;
	description?: string;
	onClick: () => void;
}) {
	return (
		<button
			type="button"
			aria-pressed={selected}
			className={cn(
				"flex w-full items-center gap-2 rounded-md px-2 text-left text-xs hover:bg-foreground/[0.06] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary",
				description ? "py-1.5" : "h-7",
				selected && "bg-foreground/[0.06]",
			)}
			onClick={onClick}
		>
			<span className="flex shrink-0 items-center text-muted-foreground">
				{icon}
			</span>
			<span className="flex min-w-0 flex-1 flex-col">
				<span className="truncate">{children}</span>
				{description ? (
					<span className="truncate text-[11px] text-muted-foreground">
						{description}
					</span>
				) : null}
			</span>
			{meta ? (
				<span className="shrink-0 truncate text-[10px] text-muted-foreground">
					{meta}
				</span>
			) : null}
			{selected ? (
				<HugeiconsIcon
					icon={Tick02Icon}
					size={14}
					className="shrink-0 text-primary"
				/>
			) : null}
		</button>
	);
}

export function IconButton({
	children,
	label,
	pressed,
	menuId,
	onClick,
	className,
}: {
	children: ReactNode;
	label: string;
	pressed?: boolean;
	menuId?: MenuName;
	onClick?: () => void;
	className?: string;
}) {
	const tooltipId = useId();
	return (
		<button
			type="button"
			aria-label={label}
			aria-describedby={tooltipId}
			aria-expanded={menuId ? pressed : undefined}
			data-demo-menu-trigger={menuId}
			onClick={onClick}
			className={cn(
				"group relative flex size-8 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary",
				pressed && "bg-foreground/[0.06] text-foreground",
				className,
			)}
		>
			{children}
			<span
				id={tooltipId}
				role="tooltip"
				className={cn(
					"pointer-events-none absolute bottom-full left-1/2 z-50 mb-2 hidden -translate-x-1/2 whitespace-nowrap rounded-md border border-border bg-[var(--popover)] px-2 py-1 text-[10px] text-foreground shadow-lg",
					// An open menu replaces the tooltip.
					!(menuId && pressed) && "group-hover:block group-focus-visible:block",
				)}
			>
				{label}
			</span>
		</button>
	);
}

export function CompactMenuButton({
	menuId,
	label,
	ariaLabel,
	icon,
	open,
	collapseOnMobile = false,
	onClick,
}: {
	menuId: MenuName;
	label: string;
	ariaLabel: string;
	icon: ReactNode;
	open: boolean;
	collapseOnMobile?: boolean;
	onClick: () => void;
}) {
	return (
		<button
			type="button"
			data-demo-menu-trigger={menuId}
			aria-label={ariaLabel}
			aria-expanded={open}
			className={cn(
				"flex h-7 min-w-0 max-w-44 items-center gap-1 rounded-md px-1.5 text-[12px] text-foreground/90 hover:bg-foreground/[0.06] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary",
				open && "bg-foreground/[0.06]",
				collapseOnMobile && "max-sm:w-8 max-sm:px-2",
			)}
			onClick={onClick}
		>
			<span className="flex shrink-0 text-muted-foreground">{icon}</span>
			<span className={cn("truncate", collapseOnMobile && "max-sm:sr-only")}>
				{label}
			</span>
			<HugeiconsIcon
				icon={ArrowDown01Icon}
				size={12}
				className={cn(
					"shrink-0 opacity-60",
					collapseOnMobile && "max-sm:hidden",
				)}
			/>
		</button>
	);
}

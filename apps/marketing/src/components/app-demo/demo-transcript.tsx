"use client";
import { HugeiconsIcon } from "@hugeicons/react";
import {
	useWebsiteMessages,
	type WebsiteMessage,
} from "./messages";
import { Loading03Icon } from "@hugeicons/core-free-icons";
import { Fragment, type ReactNode, useEffect, useRef } from "react";
import { cn } from "@/lib/utils";
import type { DemoThread, Step, Turn } from "./demo-data";
import { DesktopIcon } from "./demo-primitives";
import type { DesktopIconName } from "./desktop-icons";

const STEP_ICON: Record<Step["kind"], DesktopIconName> = {
	commands: "terminal",
	read: "note",
	edit: "pen",
	search: "search",
};

function stepLabel(step: Step, t: WebsiteMessage) {
	const count = step.count;
	switch (step.kind) {
		case "commands":
			return t("demo:ran_commands", { count });
		case "read":
			return t("demo:read_files", { count });
		case "edit":
			return t("demo:edited_files", { count });
		case "search":
			return t("demo:ran_searches", { count });
	}
}

export function formatDuration(seconds: number) {
	const s = Math.max(0, Math.round(seconds));
	return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`;
}

/** Inline `code` spans, the only markup the sample replies use. */
function richText(text: string): ReactNode {
	return text.split(/(`[^`]+`)/g).map((part, index) =>
		part.startsWith("`") && part.endsWith("`") ? (
			<code
				// biome-ignore lint/suspicious/noArrayIndexKey: positional parts
				key={index}
				className="rounded bg-foreground/[0.07] px-1 py-px font-mono text-[0.85em]"
			>
				{part.slice(1, -1)}
			</code>
		) : (
			// biome-ignore lint/suspicious/noArrayIndexKey: positional parts
			<Fragment key={index}>{part}</Fragment>
		),
	);
}

export function DemoTranscript({
	thread,
	now,
}: {
	thread: DemoThread;
	/** The current time (ms); a running reply's timer counts from its start. */
	now: number;
}) {
	const scroller = useRef<HTMLDivElement>(null);
	const last = thread.turns[thread.turns.length - 1];
	const lastText = last?.role === "assistant" ? last.text.join("").length : 0;
	const lastSteps = last?.role === "assistant" ? last.steps.length : 0;

	// Follow the conversation as it grows, like the app's transcript.
	// biome-ignore lint/correctness/useExhaustiveDependencies: scroll on growth
	useEffect(() => {
		const el = scroller.current;
		if (el) el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
	}, [thread.id, thread.turns.length, lastText, lastSteps]);

	return (
		<div
			ref={scroller}
			className="zuse-demo-scroll min-h-0 flex-1 overflow-y-auto px-4 pt-14 pb-6 sm:px-8"
		>
			<div className="mx-auto flex w-full max-w-2xl flex-col gap-6">
				{thread.turns.map((turn, index) => (
					<TurnView
						// biome-ignore lint/suspicious/noArrayIndexKey: append-only list
						key={index}
						turn={turn}
						now={now}
					/>
				))}
			</div>
		</div>
	);
}

function TurnView({ turn, now }: { turn: Turn; now: number }) {
	const { message: t } = useWebsiteMessages();
	if (turn.role === "user") {
		return (
			<div className="flex justify-end">
				<p className="max-w-[85%] whitespace-pre-wrap rounded-2xl rounded-br-md bg-foreground/[0.07] px-4 py-2.5 text-[13.5px] leading-relaxed text-foreground">
					{turn.text}
				</p>
			</div>
		);
	}
	const pending = !!turn.pending;
	return (
		<div className="flex flex-col gap-3">
			<div className="flex items-center gap-2 border-b border-border/70 pb-2 text-[12px] text-muted-foreground">
				{pending ? (
					<>
						<HugeiconsIcon
							icon={Loading03Icon}
							size={13}
							className="zuse-demo-spin animate-spin text-sky-400"
						/>
						<span className="zuse-demo-shimmer">
							{t("demo:working_for", {
								value0: formatDuration(
									turn.startedAt
										? Math.max(turn.seconds, (now - turn.startedAt) / 1000)
										: turn.seconds,
								),
							})}
						</span>
					</>
				) : (
					<span>
						{t("demo:worked_for", { value0: formatDuration(turn.seconds) })}
					</span>
				)}
			</div>
			{turn.steps.length > 0 ? (
				<ul className="flex flex-col gap-1.5">
					{turn.steps.map((step, index) => (
						<li
							// biome-ignore lint/suspicious/noArrayIndexKey: append-only list
							key={index}
							className="zuse-demo-rise flex min-w-0 items-center gap-2.5 text-[12.5px]"
						>
							<DesktopIcon
								name={STEP_ICON[step.kind]}
								size={14}
								className="text-muted-foreground"
							/>
							<span className="shrink-0 text-foreground/85">
								{stepLabel(step, t)}
							</span>
							<span className="min-w-0 truncate text-muted-foreground/80">
								{step.detail}
							</span>
						</li>
					))}
				</ul>
			) : null}
			{turn.text.length > 0 ? (
				<div className="flex flex-col gap-2.5 text-[13.5px] leading-relaxed text-foreground/90">
					{turn.text.map((paragraph, index) => (
						// biome-ignore lint/suspicious/noArrayIndexKey: positional paragraphs
						<p key={index}>{richText(paragraph)}</p>
					))}
				</div>
			) : null}
			{turn.diff && !pending ? (
				<div className="zuse-demo-rise flex w-fit items-center gap-2 rounded-lg border border-border/80 bg-foreground/[0.03] px-2.5 py-1.5 text-[12px]">
					<DesktopIcon
						name="branch"
						size={13}
						className="text-muted-foreground"
					/>
					<span className="text-foreground/85">
						{t("demo:files_changed", { count: turn.diff.files })}
					</span>
					<span className={cn("tabular-nums text-emerald-700 dark:text-emerald-400")}>
						+{turn.diff.additions}
					</span>
					<span className="tabular-nums text-rose-700 dark:text-rose-400">
						−{turn.diff.deletions}
					</span>
				</div>
			) : null}
		</div>
	);
}

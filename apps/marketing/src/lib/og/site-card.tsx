import type { CSSProperties, ReactNode } from "react";

/**
 * The site-wide share card (/og.png, 1200×630) that link previews show for
 * zuse.sh and every page without its own image. It follows the landing hero:
 * dark, with the ribbed-glass light behind it (glass-dark.jpg), the headline, the row of
 * agent marks, and the landing's workflow told in three cards: a prompt goes
 * in, agents work through the steps, a green pull request comes out.
 * Rendered with satori, so only flexbox.
 */

export const SITE_CARD_SIZE = { width: 1200, height: 630 } as const;

export const SITE_CARD_COPY = {
	badge: "Zuse Cloud is in beta",
	title: ["The workspace for", "your coding agents."],
	subtitle: "Locally or in the cloud. Review every change.",
	host: "zuse.sh",
} as const;

/** Agent marks as data URLs, keyed by the names the card uses. */
export type SiteCardMarks = Record<"zuse" | "claude" | "codex" | "antigravity" | "kiro" | "devin" | "opencode" | "grok", string>;

// The site's dark theme (global.css .dark and tiles.css).
const BG = "#0b0b0c";
const INK = "#f4f4f5";
const INK_2 = "#d2d2d6";
const MUTED = "#9a9aa1";
const LINE = "rgba(255, 255, 255, 0.08)";
const ACCENT = "#b8f03f";
const RAISED = "#1f201f";

const ROW_AGENTS = ["claude", "codex", "antigravity", "kiro", "devin", "opencode", "grok"] as const;

const OK = "#4ade80";
const DEL = "#f87171";
const FAINT = "#5f5f66";
const FILL = "rgba(255, 255, 255, 0.05)";
const FILL_STRONG = "rgba(255, 255, 255, 0.1)";
const CARD_SHADOW = "0 0 0 1px rgba(255, 255, 255, 0.09), 0 30px 60px -12px rgba(0, 0, 0, 0.75)";

const svg = (body: string, viewBox = "0 0 16 16") =>
	`data:image/svg+xml;base64,${btoa(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="${viewBox}">${body}</svg>`)}`;

const ICONS = {
	check: svg(
		`<circle cx="8" cy="8" r="8" fill="${OK}"/><path d="M4.8 8.2l2.1 2.1 4.3-4.6" fill="none" stroke="${BG}" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>`,
	),
	running: svg(
		`<circle cx="8" cy="8" r="6.5" fill="none" stroke="${FILL_STRONG}" stroke-width="2"/><path d="M8 1.5a6.5 6.5 0 0 1 6.5 6.5" fill="none" stroke="${INK}" stroke-width="2" stroke-linecap="round"/>`,
	),
	todo: svg(`<circle cx="8" cy="8" r="7" fill="none" stroke="${FILL_STRONG}" stroke-width="1.5"/>`),
	pullRequest: svg(
		`<g fill="none" stroke="${OK}" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="4" cy="3.5" r="1.8"/><circle cx="4" cy="12.5" r="1.8"/><circle cx="12" cy="12.5" r="1.8"/><path d="M4 5.3v5.4M12 10.7V6.5a2 2 0 0 0-2-2H7.5M9 3l-1.6 1.5L9 6"/></g>`,
	),
	merge: svg(
		`<g fill="none" stroke="${BG}" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="4" cy="3.5" r="1.8"/><circle cx="4" cy="12.5" r="1.8"/><circle cx="12" cy="8" r="1.8"/><path d="M4 5.3v5.4M5.6 4.6c1 2 2.6 3.2 4.6 3.4"/></g>`,
	),
	arrowUp: svg(
		`<path d="M8 13V3M3.8 7.2L8 3l4.2 4.2" fill="none" stroke="${BG}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>`,
	),
};

/** An agent mark, alone or on a small white tile. */
function Mark({ src, size, tile }: { src: string; size: number; tile?: number }) {
	if (!tile) return <img src={src} width={size} height={size} alt="" />;
	return (
		<div
			style={{
				display: "flex",
				alignItems: "center",
				justifyContent: "center",
				width: tile,
				height: tile,
				borderRadius: tile * 0.28,
				background: RAISED,
				border: `1px solid ${LINE}`,
			}}
		>
			<img src={src} width={size} height={size} alt="" />
		</div>
	);
}

type StepState = "done" | "now" | "todo";

const STEPS: readonly { label: string; agent: keyof SiteCardMarks; state: StepState }[] = [
	{ label: "Reproduce the redirect loop", agent: "claude", state: "done" },
	{ label: "Patch the expired-session check", agent: "claude", state: "done" },
	{ label: "Add regression tests", agent: "codex", state: "done" },
	{ label: "Verify in the browser", agent: "antigravity", state: "done" },
	{ label: "Open the pull request", agent: "claude", state: "done" },
];

const card = (extra: CSSProperties): CSSProperties => ({
	position: "absolute",
	display: "flex",
	flexDirection: "column",
	borderRadius: 20,
	// A little see-through, so the glass glows behind the cards as it does behind the hero's phone.
	background: "rgba(22, 22, 24, 0.84)",
	boxShadow: CARD_SHADOW,
	color: INK,
	...extra,
});

/** What goes in: one line, asked from wherever the work lives. */
function PromptCard() {
	return (
		<div style={card({ left: 744, top: 52, width: 372, padding: 8, borderRadius: 18 })}>
			<div
				style={{
					display: "flex",
					alignItems: "center",
					gap: 10,
					height: 46,
					padding: "0 6px 0 14px",
					borderRadius: 12,
					background: FILL,
					fontSize: 16,
				}}
			>
				<span style={{ padding: "2px 6px", borderRadius: 6, background: "rgba(184, 240, 63, 0.16)", color: "#c3f25c", fontWeight: 500 }}>
					@zuse
				</span>
				<span>fix the login redirect loop</span>
				<div
					style={{
						display: "flex",
						alignItems: "center",
						justifyContent: "center",
						width: 34,
						height: 34,
						marginLeft: "auto",
						borderRadius: 9,
						background: INK,
					}}
				>
					<img src={ICONS.arrowUp} width={15} height={15} alt="" />
				</div>
			</div>
		</div>
	);
}

/** The task working through its steps, each one on the agent doing it. */
function TaskCard({ marks, icon }: { marks: SiteCardMarks; icon: string }) {
	const done = STEPS.filter((step) => step.state === "done").length;
	return (
		<div style={card({ left: 704, top: 140, width: 420, padding: "22px 24px 20px" })}>
			<div style={{ display: "flex", alignItems: "center", gap: 12 }}>
				<img src={icon} width={38} height={38} style={{ borderRadius: 10 }} alt="" />
				<div style={{ display: "flex", flexDirection: "column" }}>
					<span style={{ fontSize: 18, fontWeight: 500, letterSpacing: -0.2 }}>Fix the login redirect loop</span>
					<span style={{ fontSize: 14, color: MUTED }}>Ready for review · 3 agents</span>
				</div>
			</div>
			<div style={{ display: "flex", flexDirection: "column", marginTop: 14 }}>
				{STEPS.map((step) => (
					<div key={step.label} style={{ display: "flex", alignItems: "center", gap: 12, height: 36, fontSize: 15 }}>
						<img src={ICONS[step.state === "done" ? "check" : step.state === "now" ? "running" : "todo"]} width={17} height={17} alt="" />
						<span style={{ flexGrow: 1, color: step.state === "todo" ? FAINT : INK, fontWeight: step.state === "now" ? 500 : 400 }}>
							{step.label}
						</span>
						<img src={marks[step.agent]} width={16} height={16} style={{ opacity: step.state === "todo" ? 0.35 : 1 }} alt="" />
					</div>
				))}
			</div>
			<div style={{ display: "flex", height: 5, marginTop: 12, borderRadius: 999, background: FILL }}>
				<div style={{ width: `${(done / STEPS.length) * 100}%`, height: 5, borderRadius: 999, background: OK }} />
			</div>
			<span style={{ marginTop: 8, fontSize: 13, color: MUTED }}>
				{done} of {STEPS.length} steps done
			</span>
		</div>
	);
}

/** What comes out: a pull request with its checks green. */
function PullRequestCard() {
	return (
		<div style={card({ left: 884, top: 404, width: 290, padding: "18px 20px" })}>
			<div style={{ display: "flex", alignItems: "center", gap: 9, fontSize: 15, fontWeight: 500 }}>
				<img src={ICONS.pullRequest} width={17} height={17} alt="" />
				<span>Fix the redirect loop</span>
				<span style={{ marginLeft: "auto", fontSize: 14, fontWeight: 400, color: FAINT }}>#482</span>
			</div>
			<div style={{ display: "flex", gap: 6, marginTop: 4, fontSize: 13, color: FAINT }}>
				<span style={{ color: OK }}>+42</span>
				<span style={{ color: DEL }}>−8</span>
				<span>· fix-login → main</span>
			</div>
			<div
				style={{
					display: "flex",
					gap: 14,
					marginTop: 12,
					paddingTop: 12,
					borderTop: `1px solid ${FILL_STRONG}`,
					fontSize: 13,
				}}
			>
				{["Tests", "Browser", "CI"].map((check) => (
					<div key={check} style={{ display: "flex", alignItems: "center", gap: 6 }}>
						<img src={ICONS.check} width={14} height={14} alt="" />
						{check}
					</div>
				))}
			</div>
			<div
				style={{
					display: "flex",
					alignItems: "center",
					justifyContent: "center",
					gap: 8,
					height: 38,
					marginTop: 14,
					borderRadius: 10,
					background: OK,
					color: BG,
					fontSize: 14,
					fontWeight: 500,
				}}
			>
				<img src={ICONS.merge} width={14} height={14} alt="" />
				Squash and merge
			</div>
		</div>
	);
}

/** The element satori renders for the site card. */
export function SiteCard({ marks, icon, glass }: { marks: SiteCardMarks; icon: string; glass: string }): ReactNode {
	const { width, height } = SITE_CARD_SIZE;
	const root: CSSProperties = {
		width,
		height,
		display: "flex",
		position: "relative",
		overflow: "hidden",
		fontFamily: "Geist",
		color: INK_2,
		backgroundColor: BG,
	};
	return (
		<div style={root}>
			<img src={glass} width={width} height={height} style={{ position: "absolute", left: 0, top: 0 }} alt="" />
			<TaskCard marks={marks} icon={icon} />
			<PromptCard />
			<PullRequestCard />
			<div
				style={{
					position: "absolute",
					left: 72,
					top: 64,
					bottom: 60,
					width: 620,
					display: "flex",
					flexDirection: "column",
				}}
			>
				<div style={{ display: "flex", alignItems: "center", gap: 12 }}>
					<img src={marks.zuse} width={34} height={34} alt="" />
					<span style={{ fontSize: 32, fontWeight: 600, color: INK, letterSpacing: -0.8 }}>Zuse</span>
				</div>

				<div
					style={{
						display: "flex",
						alignItems: "center",
						gap: 10,
						marginTop: 54,
						alignSelf: "flex-start",
						padding: "8px 16px 8px 14px",
						borderRadius: 10,
						background: "rgba(22, 22, 24, 0.8)",
						border: `1px solid ${FILL_STRONG}`,
						fontSize: 18,
						color: INK_2,
					}}
				>
					<div
						style={{
							width: 9,
							height: 9,
							borderRadius: 999,
							background: ACCENT,
							boxShadow: "0 0 0 4px rgba(200, 245, 66, 0.35)",
						}}
					/>
					{SITE_CARD_COPY.badge}
				</div>

				<div
					style={{
						display: "flex",
						flexDirection: "column",
						marginTop: 22,
						fontSize: 66,
						fontWeight: 500,
						lineHeight: 1.05,
						letterSpacing: -66 * 0.035,
						color: INK,
					}}
				>
					{SITE_CARD_COPY.title.map((line) => (
						// Word by word, so the gap is even: satori leaves Geist's wide side
						// bearing on a leading "f", which reads as a double space.
						<div key={line} style={{ display: "flex", gap: 66 * 0.22 }}>
							{line.split(" ").map((word) => (
								<span key={word} style={{ marginLeft: word.startsWith("f") ? -10 : 0 }}>
									{word}
								</span>
							))}
						</div>
					))}
				</div>

				<div style={{ display: "flex", alignItems: "center", gap: 12, marginTop: 30, fontSize: 24, color: INK_2 }}>
					<span>Run</span>
					<div style={{ display: "flex", gap: 5 }}>
						{ROW_AGENTS.map((name) => (
							<Mark key={name} src={marks[name]} size={18} tile={32} />
						))}
					</div>
					<span>in parallel.</span>
				</div>
				<span style={{ marginTop: 10, fontSize: 24, color: INK_2 }}>{SITE_CARD_COPY.subtitle}</span>

				<div style={{ display: "flex", alignItems: "center", gap: 10, marginTop: "auto", fontSize: 18, color: MUTED }}>
					<span style={{ fontWeight: 500, color: INK }}>{SITE_CARD_COPY.host}</span>
					<span>·</span>
					<span>Open source · Bring your own subscriptions</span>
				</div>
			</div>
		</div>
	);
}

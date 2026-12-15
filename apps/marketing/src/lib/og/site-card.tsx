import type { CSSProperties } from "react";
import icon from "./app-icon.png?inline";
// The hero's ribbed-glass shader (GlassArt.astro) drawn once in dark mode at
// 1200×630, since satori cannot run WebGL.
import glass from "./glass-dark.jpg?inline";

/**
 * The site-wide share card (/og.png) for zuse.sh and every page without its own
 * image: the hero's headline on its glass, and the landing workflow in three
 * cards. Rendered with satori, so only flexbox.
 */

const BG = "#0b0b0c";
const INK = "#f4f4f5";
const INK_2 = "#d2d2d6";
const MUTED = "#9a9aa1";
const FAINT = "#5f5f66";
const OK = "#4ade80";
const LINE = "rgba(255, 255, 255, 0.1)";

const BRANDS = import.meta.glob("../../assets/brands/*.svg", { query: "?raw", import: "default", eager: true }) as Record<
	string,
	string
>;

const dataUrl = (svg: string) => `data:image/svg+xml;base64,${btoa(svg)}`;

/** A brand mark; an <img> has no text color, so monochrome marks are filled with ink. */
const mark = (file: string) => {
	const svg = Object.entries(BRANDS).find(([path]) => path.endsWith(`/${file}.svg`))?.[1] ?? "";
	return dataUrl(svg.replaceAll("currentColor", INK).replace("<svg ", `<svg fill="${INK}" `));
};

const glyph = (body: string, stroke: string) =>
	dataUrl(
		`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="${stroke}" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">${body}</svg>`,
	);

const CHECK = dataUrl(
	`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="8" fill="${OK}"/><path d="M4.8 8.2l2.1 2.1 4.3-4.6" fill="none" stroke="${BG}" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>`,
);
const PR = glyph(`<circle cx="4" cy="3.5" r="1.8"/><circle cx="4" cy="12.5" r="1.8"/><circle cx="12" cy="12.5" r="1.8"/><path d="M4 5.3v5.4M12 10.7V6.5a2 2 0 0 0-2-2H7.5M9 3L7.4 4.5 9 6"/>`, OK);
const MERGE = glyph(`<circle cx="4" cy="3.5" r="1.8"/><circle cx="4" cy="12.5" r="1.8"/><circle cx="12" cy="8" r="1.8"/><path d="M4 5.3v5.4M5.6 4.6c1 2 2.6 3.2 4.6 3.4"/>`, BG);
const SEND = glyph(`<path d="M8 13V3M3.8 7.2L8 3l4.2 4.2"/>`, BG);

const AGENTS = ["claude-color", "codex-color", "antigravity-color", "kiro-color", "devin-color", "opencode-mark", "grok-mark"];

const STEPS = [
	["Reproduce the redirect loop", "claude-color"],
	["Patch the expired-session check", "claude-color"],
	["Add regression tests", "codex-color"],
	["Verify in the browser", "antigravity-color"],
	["Open the pull request", "claude-color"],
];

const row = (extra: CSSProperties = {}): CSSProperties => ({ display: "flex", alignItems: "center", ...extra });

// A little see-through, so the glass glows behind the cards as it does behind the hero's phone.
const card = (extra: CSSProperties): CSSProperties => ({
	position: "absolute",
	display: "flex",
	flexDirection: "column",
	borderRadius: 20,
	background: "rgba(22, 22, 24, 0.84)",
	boxShadow: `0 0 0 1px ${LINE}, 0 30px 60px -12px rgba(0, 0, 0, 0.75)`,
	color: INK,
	...extra,
});

const Img = ({ src, size, style }: { src: string; size: number; style?: CSSProperties }) => (
	<img src={src} width={size} height={size} style={style} alt="" />
);

export function SiteCard() {
	return (
		<div style={{ width: 1200, height: 630, display: "flex", position: "relative", background: BG, fontFamily: "Geist", color: INK_2 }}>
			<img src={glass} width={1200} height={630} style={{ position: "absolute" }} alt="" />

			{/* The task, each step done by its own agent */}
			<div style={card({ left: 704, top: 140, width: 420, padding: "22px 24px 14px" })}>
				<div style={row({ gap: 12, marginBottom: 12 })}>
					<Img src={icon} size={38} style={{ borderRadius: 10 }} />
					<div style={{ display: "flex", flexDirection: "column" }}>
						<span style={{ fontSize: 18, fontWeight: 500 }}>Fix the login redirect loop</span>
						<span style={{ fontSize: 14, color: MUTED }}>Ready for review · 3 agents</span>
					</div>
				</div>
				{STEPS.map(([label, agent]) => (
					<div key={label} style={row({ gap: 12, height: 36, fontSize: 15 })}>
						<Img src={CHECK} size={17} />
						<span style={{ flexGrow: 1 }}>{label}</span>
						<Img src={mark(agent)} size={16} />
					</div>
				))}
			</div>

			{/* The prompt it started from */}
			<div style={card({ left: 744, top: 52, width: 372, padding: 8, borderRadius: 18 })}>
				<div style={row({ gap: 10, height: 46, padding: "0 6px 0 14px", borderRadius: 12, background: "rgba(255, 255, 255, 0.05)", fontSize: 16 })}>
					<span style={{ padding: "2px 6px", borderRadius: 6, background: "rgba(184, 240, 63, 0.16)", color: "#c3f25c", fontWeight: 500 }}>
						@zuse
					</span>
					fix the login redirect loop
					<div style={row({ justifyContent: "center", width: 34, height: 34, marginLeft: "auto", borderRadius: 9, background: INK })}>
						<Img src={SEND} size={15} />
					</div>
				</div>
			</div>

			{/* The pull request it ends in */}
			<div style={card({ left: 884, top: 404, width: 290, padding: "18px 20px" })}>
				<div style={row({ gap: 9, fontSize: 15, fontWeight: 500 })}>
					<Img src={PR} size={17} />
					Fix the redirect loop
					<span style={{ marginLeft: "auto", fontWeight: 400, color: FAINT }}>#482</span>
				</div>
				<div style={row({ gap: 6, marginTop: 4, fontSize: 13, color: FAINT })}>
					<span style={{ color: OK }}>+42</span>
					<span style={{ color: "#f87171" }}>−8</span>· fix-login → main
				</div>
				<div style={row({ gap: 14, marginTop: 12, paddingTop: 12, borderTop: `1px solid ${LINE}`, fontSize: 13 })}>
					{["Tests", "Browser", "CI"].map((check) => (
						<div key={check} style={row({ gap: 6 })}>
							<Img src={CHECK} size={14} />
							{check}
						</div>
					))}
				</div>
				<div style={row({ justifyContent: "center", gap: 8, height: 38, marginTop: 14, borderRadius: 10, background: OK, color: BG, fontSize: 14, fontWeight: 500 })}>
					<Img src={MERGE} size={14} />
					Squash and merge
				</div>
			</div>

			{/* The hero copy */}
			<div style={{ position: "absolute", left: 72, top: 64, bottom: 60, display: "flex", flexDirection: "column" }}>
				<div style={row({ gap: 12, fontSize: 32, fontWeight: 600, color: INK })}>
					<Img src={mark("zuse-logo")} size={34} />
					Zuse
				</div>
				<div style={row({ alignSelf: "flex-start", gap: 10, marginTop: 54, padding: "8px 16px 8px 14px", borderRadius: 10, border: `1px solid ${LINE}`, background: "rgba(22, 22, 24, 0.8)", fontSize: 18 })}>
					<div style={{ width: 9, height: 9, borderRadius: 999, background: "#b8f03f", boxShadow: "0 0 0 4px rgba(200, 245, 66, 0.35)" }} />
					Zuse Cloud is in beta
				</div>
				<div style={{ display: "flex", flexDirection: "column", marginTop: 22, fontSize: 66, fontWeight: 500, lineHeight: 1.05, letterSpacing: -2.3, color: INK }}>
					{/* Word by word: satori keeps Geist's wide side bearing on a leading "f", which reads as a double space. */}
					{["The workspace for", "your coding agents."].map((line) => (
						<div key={line} style={{ display: "flex", gap: 14 }}>
							{line.split(" ").map((word) => (
								<span key={word} style={{ marginLeft: word === "for" ? -10 : 0 }}>
									{word}
								</span>
							))}
						</div>
					))}
				</div>
				<div style={row({ gap: 12, marginTop: 30, fontSize: 24 })}>
					Run
					<div style={{ display: "flex", gap: 5 }}>
						{AGENTS.map((agent) => (
							<div key={agent} style={row({ justifyContent: "center", width: 32, height: 32, borderRadius: 9, border: `1px solid ${LINE}`, background: "#1f201f" })}>
								<Img src={mark(agent)} size={18} />
							</div>
						))}
					</div>
					in parallel.
				</div>
				<span style={{ marginTop: 10, fontSize: 24 }}>Locally or in the cloud. Review every change.</span>
				<div style={row({ gap: 10, marginTop: "auto", fontSize: 18, color: MUTED })}>
					<span style={{ fontWeight: 500, color: INK }}>zuse.sh</span>·<span>Open source · Bring your own subscriptions</span>
				</div>
			</div>
		</div>
	);
}

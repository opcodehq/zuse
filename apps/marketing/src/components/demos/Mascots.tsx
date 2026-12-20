import { useId } from "react";

// The Intern mascots as soft, lit 3D toys: a teal cube, a blue drop and a citron
// bolt in the shape of the Zuse mark. Each is an extruded body, a key light, a
// shadow on the floor and a pair of blinking eyes.

export type MascotKind = "cube" | "drop" | "bolt";

const ZUSE_PATH =
	"M5730 8469 c-88 -15 -214 -63 -292 -112 -96 -60 -175 -142 -300 -312 -57 -77 -176 -237 -264 -355 -449 -601 -700 -950 -730 -1015 -64 -136 4 -310 146 -374 65 -29 60 -30 995 24 501 28 706 38 711 32 7 -7 -35 -63 -385 -517 -147 -190 -285 -368 -307 -396 -21 -29 -100 -130 -175 -225 -296 -379 -565 -736 -588 -783 -19 -37 -25 -65 -25 -115 -1 -112 53 -197 164 -257 34 -18 73 -19 970 -19 l935 0 85 23 c163 45 337 156 434 278 23 28 98 122 167 210 69 87 247 312 395 499 148 187 340 430 426 540 87 110 204 260 261 332 58 73 115 157 127 185 34 77 38 186 11 259 -26 70 -95 142 -164 175 l-52 24 -408 0 -408 0 -37 -29 c-37 -29 -613 -452 -832 -611 -106 -77 -243 -178 -475 -350 -49 -37 -166 -123 -260 -192 -93 -68 -223 -164 -288 -212 -65 -48 -114 -79 -108 -69 34 62 1258 1240 2336 2248 268 251 580 549 598 571 10 13 30 49 45 81 23 49 27 71 27 143 0 71 -4 94 -26 141 -33 71 -87 125 -158 158 l-56 26 -1220 1 c-696 1 -1243 -2 -1275 -7z";

const LOOK: Record<MascotKind, { light: string; mid: string; dark: string; side: string }> = {
	cube: { light: "#8cf0de", mid: "#4fcbb8", dark: "#2a9585", side: "#237b6e" },
	drop: { light: "#8ad8fa", mid: "#4cb0e6", dark: "#2c7fbf", side: "#236aa3" },
	bolt: { light: "#f3fa98", mid: "#e6f451", dark: "#aeb827", side: "#8a921b" },
};

function Body({ kind, fill }: { kind: MascotKind; fill: string }) {
	if (kind === "cube") return <rect x="16" y="18" width="68" height="64" rx="22" fill={fill} transform="rotate(-9 50 50)" />;
	if (kind === "drop")
		return <path d="M47 14c18-2 34 10 37 30 3 21-8 40-30 42-21 2-38-10-40-30-2-18 7-28 14-33 6-5 11-8 19-9Z" fill={fill} />;
	// The mark's 484-unit box fitted to 8..92, as one transform so it also works inside a clipPath
	return <path d={ZUSE_PATH} fill={fill} transform="translate(-59.686 -58.99) scale(0.173554) translate(0 1254) scale(0.1 -0.1)" />;
}

const EYES: Record<MascotKind, { x: number; y: number; w: number; h: number }[]> = {
	cube: [
		{ x: 38, y: 42, w: 8, h: 16 },
		{ x: 54, y: 40, w: 8, h: 16 },
	],
	drop: [
		{ x: 50, y: 50, w: 8, h: 13 },
		{ x: 63, y: 50, w: 8, h: 13 },
	],
	bolt: [
		{ x: 38, y: 47, w: 7, h: 14 },
		{ x: 52, y: 45, w: 7, h: 14 },
	],
};

export function Mascot({
	kind,
	size = 96,
	delay = 0,
	className,
	bare,
}: {
	kind: MascotKind;
	size?: number;
	/** Offsets the bob and blink so a group doesn't move in step. */
	delay?: number;
	className?: string;
	/** Just the body: no floor shadow, a square box, no bobbing. For avatars. */
	bare?: boolean;
}) {
	const id = useId().replace(/[^a-zA-Z0-9_-]/g, "");
	const c = LOOK[kind];
	return (
		<span className={`mascot ${bare ? "mascot-bare " : ""}${className ?? ""}`} style={{ width: size, height: size, "--md": `${delay}s` } as React.CSSProperties} aria-hidden>
			<svg viewBox={bare ? "4 4 92 92" : "0 0 100 110"} width={size} height={bare ? size : size * 1.1} overflow="visible">
				<defs>
					<linearGradient id={`${id}-g`} x1="0.15" y1="0" x2="0.85" y2="1">
						<stop offset="0" stopColor={c.light} />
						<stop offset="0.55" stopColor={c.mid} />
						<stop offset="1" stopColor={c.dark} />
					</linearGradient>
					<radialGradient id={`${id}-hi`} cx="0.32" cy="0.22" r="0.45">
						<stop offset="0" stopColor="#fff" stopOpacity="0.75" />
						<stop offset="1" stopColor="#fff" stopOpacity="0" />
					</radialGradient>
					<radialGradient id={`${id}-lo`} cx="0.75" cy="0.95" r="0.6">
						<stop offset="0" stopColor="#000" stopOpacity="0.22" />
						<stop offset="1" stopColor="#000" stopOpacity="0" />
					</radialGradient>
					<clipPath id={`${id}-clip`}>
						<Body kind={kind} fill="#000" />
					</clipPath>
					<filter id={`${id}-blur`} x="-50%" y="-50%" width="200%" height="200%">
						<feGaussianBlur stdDeviation="3" />
					</filter>
				</defs>
				{!bare && <ellipse className="mascot-floor" cx="50" cy="102" rx="30" ry="5" fill="#000" opacity="0.22" filter={`url(#${id}-blur)`} />}
				<g className="mascot-body">
					{/* Extrusion: the body again, a little lower and darker */}
					<g transform="translate(2.5 4)">
						<Body kind={kind} fill={c.side} />
					</g>
					<Body kind={kind} fill={`url(#${id}-g)`} />
					<g clipPath={`url(#${id}-clip)`}>
						<rect x="0" y="0" width="100" height="100" fill={`url(#${id}-lo)`} />
						<rect x="0" y="0" width="100" height="100" fill={`url(#${id}-hi)`} />
					</g>
					{kind === "cube" && <circle cx="70" cy="27" r="4.2" fill="#f6e3a1" />}
					<g className="mascot-eyes">
						{EYES[kind].map((e) => (
							<rect key={e.x} x={e.x} y={e.y} width={e.w} height={e.h} rx={e.w / 2} fill="#1c2422" />
						))}
					</g>
				</g>
			</svg>
		</span>
	);
}

import { useId } from "react";

// Brand marks copied from the desktop app's icon assets (crates/ui/assets/icons)
// into src/assets/brands, so the site draws the same logos as the app. The
// full-color agent marks (*-color.svg) come from @lobehub/icons-static-svg (MIT).
const RAW = import.meta.glob("../../assets/brands/*.svg", {
	query: "?raw",
	import: "default",
	eager: true,
}) as Record<string, string>;

const FILES = {
	claude: "claude-color",
	codex: "codex-color",
	gemini: "gemini-mark",
	antigravity: "antigravity-color",
	opencode: "opencode-mark",
	grok: "grok-mark",
	kiro: "kiro-color",
	devin: "devin-color",
	pi: "pi-mark",
	hermes: "hermes-mark",
	boxd: "boxd-mark",
	slack: "slack-mark",
	linear: "site-linear",
	github: "site-github",
	gitlab: "site-gitlab",
	notion: "site-notion",
	zuse: "zuse-logo",
} as const;

export type BrandName = keyof typeof FILES;

/** Each mark's own color; marks without one take the surrounding text color. */
export const BRANDS: Record<BrandName, { label: string; color?: string }> = {
	claude: { label: "Claude Code", color: "#d97757" },
	codex: { label: "Codex" },
	gemini: { label: "Gemini", color: "#4f8df5" },
	antigravity: { label: "Antigravity", color: "#3b82f6" },
	opencode: { label: "OpenCode" },
	grok: { label: "Grok Build" },
	kiro: { label: "Kiro" },
	devin: { label: "Devin" },
	pi: { label: "Pi" },
	hermes: { label: "Hermes" },
	boxd: { label: "boxd" },
	slack: { label: "Slack" },
	linear: { label: "Linear", color: "#5e6ad2" },
	github: { label: "GitHub" },
	gitlab: { label: "GitLab", color: "#fc6d26" },
	notion: { label: "Notion" },
	zuse: { label: "Zuse" },
};

function markup(name: BrandName): string {
	const key = Object.keys(RAW).find((path) => path.endsWith(`/${FILES[name]}.svg`));
	return key ? RAW[key] : "";
}

export function Brand({
	name,
	size = 16,
	className,
	color,
}: {
	name: BrandName;
	size?: number;
	className?: string;
	/** Overrides the brand color, e.g. to draw a mark in ink on a dark tile. */
	color?: string;
}) {
	// Unique gradient ids per instance, so a hidden copy can't blank the others.
	const suffix = useId().replace(/[^a-zA-Z0-9_-]/g, "");
	const html = markup(name)
		.replace(/<title>.*?<\/title>/, "")
		.replace(/\sstyle="[^"]*"/, "")
		.replace(/\swidth="[^"]*"/, "")
		.replace(/\sheight="[^"]*"/, "")
		.replace("<svg ", '<svg width="100%" height="100%" ')
		.replace(/id="([^"]+)"/g, `id="$1-${suffix}"`)
		.replace(/url\(#([^)]+)\)/g, `url(#$1-${suffix})`);
	return (
		<span
			aria-hidden
			className={className}
			style={{
				display: "inline-flex",
				flexShrink: 0,
				width: size,
				height: size,
				color: color ?? BRANDS[name].color ?? "currentColor",
			}}
			// Static, repository-owned SVG markup copied from the app's assets.
			// biome-ignore lint/security/noDangerouslySetInnerHtml: trusted constant
			dangerouslySetInnerHTML={{ __html: html }}
		/>
	);
}

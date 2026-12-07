import { type CSSProperties, useEffect, useId, useState } from "react";
import { APP_ICONS, type AppIconName } from "./app-icons";

export type Provider = "claude" | "codex" | "gemini" | "opencode";

export const PROVIDERS: Record<
	Provider,
	{ label: string; color?: string; models: string[] }
> = {
	claude: {
		label: "Claude Code",
		color: "#d97757",
		models: ["Opus", "Sonnet", "Haiku"],
	},
	codex: { label: "Codex", models: ["GPT-5.4", "GPT-5.3 Codex", "GPT-5.1 Mini"] },
	gemini: {
		label: "Gemini",
		color: "#6f9cf5",
		models: ["Gemini 3 Pro", "Gemini 3 Flash"],
	},
	opencode: { label: "OpenCode", models: ["GLM-4.6", "Qwen3 Coder"] },
};

/** The desktop app's own pixel glyphs. */
export function AppIcon({
	name,
	size = 14,
	className,
	style,
}: {
	name: AppIconName;
	size?: number;
	className?: string;
	style?: CSSProperties;
}) {
	// Gradient ids inside the markup must be unique per instance: a copy of the
	// same icon inside a hidden element would otherwise blank every other one.
	const suffix = useId().replace(/[^a-zA-Z0-9_-]/g, "");
	const html = APP_ICONS[name].replace(/id="([^"]+)"/g, `id="$1-${suffix}"`).replace(/url\(#([^)]+)\)/g, `url(#$1-${suffix})`);
	return (
		<span
			aria-hidden
			className={`zd-icon${className ? ` ${className}` : ""}`}
			style={{ width: size, height: size, ...style }}
			// Static, repository-owned SVG markup from the app's icon assets.
			dangerouslySetInnerHTML={{ __html: html }}
		/>
	);
}

export function ProviderLogo({
	provider,
	size = 14,
}: {
	provider: Provider;
	size?: number;
}) {
	const color = PROVIDERS[provider].color;
	return (
		<AppIcon
			name={provider}
			size={size}
			style={{ color: color ?? "var(--ss-text-strong)" }}
		/>
	);
}

/** Follows the site's light/dark class so the stages match the page. */
export function useSiteTheme(): "light" | "dark" {
	const [theme, setTheme] = useState<"light" | "dark">("light");
	useEffect(() => {
		const root = document.documentElement;
		const read = () =>
			setTheme(root.classList.contains("dark") ? "dark" : "light");
		read();
		const observer = new MutationObserver(read);
		observer.observe(root, { attributes: true, attributeFilter: ["class"] });
		return () => observer.disconnect();
	}, []);
	return theme;
}

const FONTS = {
	"--ss-font": '"Geist Variable", system-ui, sans-serif',
	"--ss-mono": '"Geist Mono Variable", ui-monospace, monospace',
};

/** Stage tokens shared by every demo: the site's type and an ink accent, per theme. */
export const STAGE_TOKENS = {
	light: { ...FONTS, "--ss-accent": "#18181b" },
	dark: { ...FONTS, "--ss-accent": "#3f3f46" },
} as const;

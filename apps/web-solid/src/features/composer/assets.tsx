// Composer-only glyphs from crates/icons and agent brand marks.
import { harnessTint } from "@/ui/harness";
import { Icon } from "@/ui/Icon";
import { type JSX } from "@solidjs/web";

/** Composer controls use the same selected icon set as the rest of the app. */
export function Glyph(props: { name: string; size?: number; class?: string; style?: JSX.CSSProperties }) {
  return <Icon {...props} />;
}

const BRANDS: Record<string, string> = {
  "claude-code": "claude-mark", cliproxyapi: "claude-mark", mock: "claude-mark", codex: "codex-mark", cursor: "cursor-mark", devin: "devin-mark",
  grok: "grok-mark", hermes: "hermes-mark", pi: "pi-mark", omp: "omp-mark", muse: "muse-mark", opencode: "opencode-mark",
  antigravity: "antigravity-mark", zuse: "zuse-logo", kiro: "kiro-mark", gemini: "gemini-mark", "acp-gemini": "gemini-mark",
};
export const brandIcon = (harness: string | undefined) => (harness ? BRANDS[harness] ?? "terminal" : "terminal");

export function BrandMark(props: { harness: string | undefined; size?: number }) {
  return <Icon name={brandIcon(props.harness)} size={props.size ?? 14} style={{ color: harnessTint(props.harness) ?? "currentColor" }} />;
}

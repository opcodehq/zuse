import { BRANDS, Brand, type BrandName } from "./brands";

// The hero's agents as a fixed row of marks in their own colors. A mark's name
// shows in a tooltip on hover or focus; the row itself never changes width.

const AGENTS: BrandName[] = ["claude", "codex", "antigravity", "grok", "opencode", "kiro", "devin", "pi", "hermes"];

export function AgentCluster() {
	return (
		<span className="agent-row">
			{AGENTS.map((name) => (
				// biome-ignore lint/a11y/noNoninteractiveTabindex: focus reveals the name like hover does
				<span key={name} className="agent-mark" role="img" tabIndex={0} aria-label={BRANDS[name].label}>
					<Brand name={name} size={19} className="agent-mark-logo" />
					<span className="agent-tip" aria-hidden>
						{BRANDS[name].label}
					</span>
				</span>
			))}
		</span>
	);
}

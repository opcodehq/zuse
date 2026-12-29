import { formatTokens } from "@/features/composer/Controls";
import { Show } from "solid-js";
import type { Compaction } from "./compaction";

const LABELS: Record<Compaction["state"], string> = {
  running: "Compacting context…",
  done: "Context compacted",
  failed: "Couldn't compact context",
};

export function CompactionLine(props: { compaction: Compaction }) {
  const tokens = () => (props.compaction.state === "done" ? props.compaction.tokens : null);
  return (
    <div class="t-compaction" data-state={props.compaction.state}>
      <span class="t-agent-switch-line" />
      <span class={props.compaction.state === "running" ? "shimmer" : undefined}>{LABELS[props.compaction.state]}</span>
      <Show when={tokens()}>{(size) => <span class="t-compaction-tokens">{formatTokens(size()[0])} → {formatTokens(size()[1])} tokens</span>}</Show>
      <span class="t-agent-switch-line" />
    </div>
  );
}

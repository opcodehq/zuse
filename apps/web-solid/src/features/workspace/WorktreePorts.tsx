// The ports of the chat's own worktree.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import type { WorktreeEnvironment } from "@/features/projects/types";
import { Icon } from "@/ui/Icon";
import { IconButton } from "@/ui/primitives";
import { createSignal, Show } from "solid-js";
import { hostParams, keyedWatch, type Target } from "./store";
import { copyText } from "./util";

export function WorktreePorts(props: { target: Target }) {
  const [ports, setPorts] = createSignal<number[]>([]);
  keyedWatch(
    () => [props.target.chatId, props.target.archived, state.connection.kind === "connected", state.epoch] as const,
    ([chatId, , live]) => {
      if (!live) return;
      let current = true;
      rpc.call<WorktreeEnvironment | null>(M.GET_WORKTREE_ENVIRONMENT, hostParams(props.target, { chatId })).then(
        (value) => { if (current) setPorts(value?.ports ?? []); },
        // A computer on an older version has none to show.
        () => { if (current) setPorts([]); },
      );
      return { cancel() { current = false; } };
    },
  );
  const range = () => (ports().length > 1 ? `${ports()[0]}–${ports()[ports().length - 1]}` : `${ports()[0]}`);
  return (
    <Show when={ports().length}>
      <div class="ws-summary-row ws-summary-ports">
        <span class="ws-summary-icon"><Icon name="terminal" size={16} /></span>
        <span class="ws-truncate ws-grow">{ports().length > 1 ? "Ports" : "Port"}</span>
        <span class="ws-summary-meta">
          {range()}
          {/* The first one is what ZUSE_PORT holds. */}
          <IconButton icon="copy" label={`Copy port ${ports()[0]}`} size="sm" iconSize={14} onClick={() => copyText(`${ports()[0]}`, `Port ${ports()[0]} copied`)} />
        </span>
      </div>
    </Show>
  );
}

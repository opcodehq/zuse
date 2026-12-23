// What the chat's worktree has of its own: its ports, the variables naming them, copied files and its teardown.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import type { WorktreeEnvironment } from "@/features/projects/types";
import { Icon } from "@/ui/Icon";
import { IconButton } from "@/ui/primitives";
import { createSignal, For, Show } from "solid-js";
import { hostParams, keyedWatch, type Target } from "./store";
import { copyText } from "./util";

const [open, setOpen] = createSignal(false);

export const portRange = (ports: readonly number[]) => (ports.length > 1 ? `${ports[0]}–${ports[ports.length - 1]}` : `${ports[0] ?? ""}`);

/** The variables as rows, ports first; the numbered ports share one row. */
export function variableRows(environment: Pick<WorktreeEnvironment, "ports" | "variables">) {
  const numbered = environment.variables.filter((v) => /^ZUSE_PORT_\d+$/.test(v.name));
  const rest = environment.variables.filter((v) => !v.name.startsWith("ZUSE_PORT"));
  const base = environment.variables.filter((v) => v.name === "ZUSE_PORT");
  const extra = numbered.length
    ? [{ name: numbered.length > 1 ? `ZUSE_PORT_1–${numbered.length}` : "ZUSE_PORT_1", value: portRange(environment.ports.slice(1)) }]
    : [];
  return [...base, ...extra, ...rest];
}

export function WorktreeEnvironmentRows(props: { target: Target; onOutput: () => void }) {
  const [environment, setEnvironment] = createSignal<WorktreeEnvironment | null>(null);
  keyedWatch(
    () => [props.target.chatId, props.target.archived, state.connection.kind === "connected", state.epoch] as const,
    ([chatId, , live]) => {
      if (!live) return;
      let current = true;
      rpc.call<WorktreeEnvironment | null>(M.GET_WORKTREE_ENVIRONMENT, hostParams(props.target, { chatId })).then(
        (value) => { if (current) setEnvironment(() => value); },
        // A computer on an older version has none to show.
        () => { if (current) setEnvironment(null); },
      );
      return { cancel() { current = false; } };
    },
  );
  return (
    <Show when={environment()}>
      {(own) => (
        <Show when={own().variables.length || own().files.length || own().teardown}>
          <button type="button" class="ws-summary-row ws-summary-action" aria-expanded={open() ? "true" : "false"} aria-label="Environment" onClick={() => setOpen((v) => !v)}>
            <span class="ws-summary-icon"><Icon name="terminal" size={16} /></span>
            <span class="ws-truncate ws-grow">Environment</span>
            <span class="ws-summary-meta">
              {own().teardown?.error ? "Teardown failed" : own().ports.length ? `Ports ${portRange(own().ports)}` : ""}
              <Icon name="alt-arrow-down" size={12} class="ws-summary-chevron" />
            </span>
          </button>
          <Show when={open()}>
            <For each={variableRows(own())}>
              {(variable) => (
                <div class="ws-summary-sub ws-summary-variable" title={variable.value}>
                  <span class="ws-summary-task-text">
                    <span class="ws-truncate ws-mono ws-summary-command">{variable.name}</span>
                    <span class="ws-truncate">{variable.value}</span>
                  </span>
                  <IconButton icon="copy" label={`Copy ${variable.name}`} size="sm" iconSize={14} onClick={() => copyText(variable.value, `${variable.name} copied`)} />
                </div>
              )}
            </For>
            <For each={own().files}>
              {(file) => (
                <div class="ws-summary-sub ws-summary-file">
                  <span>{file.skipped ? `Skipped ${file.path}: ${file.skipped}` : `Copied ${file.path}`}</span>
                </div>
              )}
            </For>
            <Show when={own().teardown}>
              {(teardown) => (
                <div class="ws-summary-sub ws-summary-file">
                  <span>{teardown().error ? `${teardown().actionName} (teardown) failed: ${teardown().error}` : `${teardown().actionName} (teardown) finished`}</span>
                </div>
              )}
            </Show>
            <Show when={own().variables.length || own().teardown?.terminalId}>
              <div class="ws-summary-sub ws-summary-stop-all">
                <Show
                  when={own().variables.length}
                  fallback={<button type="button" onClick={() => props.onOutput()}>Show output</button>}
                >
                  <button type="button" onClick={() => copyText(own().variables.map((v) => `${v.name}=${v.value}`).join("\n"), "Variables copied")}>Copy all</button>
                </Show>
              </div>
            </Show>
          </Show>
        </Show>
      )}
    </Show>
  );
}

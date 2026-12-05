// Hosted sidebar: cloud tasks take the place of local threads, in the same rows desktop uses.
import { navigate, view } from "@/core/view";
import { TerminalSpinner } from "@/ui/loaders";
import { Icon } from "@/ui/Icon";
import { createEffect, createMemo, For, Show } from "solid-js";
import { openCloud } from "../index";
import { owner, ownerKey, signedIn } from "../account";
import { archiveVisible } from "./Archives";
import { taskStatus } from "./CloudTask";
import { cloud, loadWorkspaces, workspaceLabel } from "./state";
import type { Workspace } from "./types";

const settingsOpen = () => view.route.kind === "settings" && view.route.section === "cloud";

export function CloudNav() {
  const row = (label: string, icon: string, onClick: () => void, current?: () => boolean) => (
    <button type="button" class="sb-nav-row" aria-current={current?.() ? "page" : undefined} onClick={onClick}>
      <Icon name={icon} size={14} />
      <span>{label}</span>
    </button>
  );
  return (
    <nav class="sb-nav" aria-label="Main">
      {row("New task", "dither-chat", () => navigate({ kind: "chat" }), () => view.route.kind === "chat")}
      {row("Cloud workspaces", "dither-cloud", () => openCloud("setup"), settingsOpen)}
    </nav>
  );
}

export function CloudTasks() {
  createEffect(() => [ownerKey(owner()), cloud.workspaces.loaded] as const, ([key, loaded]) => {
    if (key && !loaded) void loadWorkspaces();
  });
  const rows = createMemo(() => cloud.workspaces.rows.filter(row => row.state !== "deleted" && !archiveVisible(row)));
  const open = (row: Workspace) => navigate({ kind: "cloudTask", workspaceId: row.workspaceId });
  const selected = (row: Workspace) => view.route.kind === "cloudTask" && view.route.workspaceId === row.workspaceId;
  const repository = (row: Workspace) => {
    const project = cloud.context.projects.find(item => item.projectId === row.projectId);
    return project?.displayName ?? project?.name ?? null;
  };
  return (
    <div class="sb-cloud">
      <div class="sb-heading"><span class="sb-heading-label">Tasks</span></div>
      <div class="sb-cloud-list" role="list" aria-label="Cloud tasks">
        <Show when={cloud.workspaces.error}>
          {message => (
            <div class="sb-cloud-note" role="alert" data-tone="error">
              <span>{message()}</span>
              <button type="button" onClick={() => void loadWorkspaces()}>Retry</button>
            </div>
          )}
        </Show>
        <For each={rows()} fallback={<Show when={signedIn() && !cloud.workspaces.error}><div class="sb-cloud-note">{cloud.workspaces.loading ? "Loading tasks…" : "No tasks yet"}</div></Show>}>
          {row => {
            const status = () => taskStatus(row);
            return (
              <div class="sb-row sb-task" role="listitem" data-two-line="true" data-selected={selected(row) ? "true" : undefined} style={{ height: "46px" }}>
                <button type="button" class="sb-row-open sb-focus" aria-current={selected(row) ? "page" : undefined} aria-label={`${workspaceLabel(row)}, ${status().label.toLowerCase()}`} onClick={() => open(row)}>
                  <span class="sb-row-body">
                    <span class="sb-row-line"><span class="sb-row-title">{workspaceLabel(row)}</span></span>
                    <span class="sb-row-meta">
                      <span class="sb-task-status" data-tone={status().tone}>
                        <Show when={status().tone === "busy"} fallback={<span class="sb-task-dot" aria-hidden="true" />}><TerminalSpinner size={10} decorative /></Show>
                        {status().label}
                      </span>
                      <Show when={repository(row)}>{name => <span class="sb-row-loc">{name()}</span>}</Show>
                    </span>
                  </span>
                </button>
              </div>
            );
          }}
        </For>
      </div>
    </div>
  );
}

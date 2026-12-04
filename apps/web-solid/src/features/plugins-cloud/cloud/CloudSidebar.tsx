// Hosted sidebar: cloud tasks take the place of local threads, in the same rows desktop uses.
import { navigate, view } from "@/core/view";
import { openCloudWorkspace } from "@/features/connection/cloud";
import { StatusMark } from "@/features/sidebar/Row";
import { Icon } from "@/ui/Icon";
import { toast } from "@/ui/primitives";
import { createEffect, createMemo, For, Show } from "solid-js";
import { openCloud } from "../index";
import { owner, ownerKey, signedIn } from "../account";
import { archiveVisible } from "./Archives";
import { cloud, loadWorkspaces, openHistory, workspaceLabel } from "./state";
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

function indicator(row: Workspace) {
  if (["starting", "provisioning", "creating", "pausing"].includes(row.state)) return "working" as const;
  if (["failed", "blocked"].includes(row.state)) return "errored" as const;
  return "idle" as const;
}
const trail = (row: Workspace) => ({ paused: "Paused", failed: "Failed", blocked: "Blocked", starting: "Starting", provisioning: "Starting", creating: "Starting", pausing: "Pausing" } as Record<string, string>)[row.state] ?? "";

export function CloudTasks() {
  createEffect(() => [ownerKey(owner()), cloud.workspaces.loaded] as const, ([key, loaded]) => {
    if (key && !loaded) void loadWorkspaces();
  });
  const rows = createMemo(() => cloud.workspaces.rows.filter(row => row.state !== "deleted" && !archiveVisible(row)));
  const open = (row: Workspace) => {
    const account = owner();
    if (!account) return;
    if (["failed", "blocked", "deleting"].includes(row.state)) return void openHistory(row.workspaceId, row.initialSessionId || null);
    // Browsers can block the new tab; say so instead of doing nothing.
    try { openCloudWorkspace({ workspaceId: row.workspaceId, accountId: account.accountId, organizationId: account.organizationId }); }
    catch (error) { toast(error instanceof Error ? error.message : "Could not open this cloud workspace.", "danger"); }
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
          {row => (
            <div class="sb-row" role="listitem" style={{ height: "30px" }}>
              <button type="button" class="sb-row-open sb-focus" aria-label={`${workspaceLabel(row)}${trail(row) ? `, ${trail(row).toLowerCase()}` : ""}`} onClick={() => open(row)}>
                <span class="sb-row-body">
                  <span class="sb-row-line">
                    <Show when={indicator(row) !== "idle"}><StatusMark chatId={row.workspaceId} status={indicator(row)} /></Show>
                    <span class="sb-row-title">{workspaceLabel(row)}</span>
                  </span>
                </span>
              </button>
              <span class="sb-row-trail"><span class="sb-row-time">{trail(row)}</span></span>
            </div>
          )}
        </For>
      </div>
    </div>
  );
}

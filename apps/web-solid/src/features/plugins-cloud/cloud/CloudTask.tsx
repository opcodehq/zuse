// One cloud task inside the hosted shell: its live workspace conversation, embedded beside the task sidebar.
// The frame runs the same app against the task's workspace (#cloud=), with its own sidebar hidden.
import { narrowLayout, setSidebarVisible, sidebarVisible, view } from "@/core/view";
import { openCloudWorkspace } from "@/features/connection/cloud";
import { FRAME_PARAM } from "@/features/connection/multi/model";
import { Icon } from "@/ui/Icon";
import { IconButton, toast } from "@/ui/primitives";
import { GlyphSpinner } from "@/ui/loaders";
import { createMemo, onCleanup, Show } from "solid-js";
import { owner } from "../account";
import { History } from "./History";
import { cloud, loadWorkspaces, openHistory, workspaceLabel } from "./state";
import type { Workspace } from "./types";
import "./cloud-task.css";

const starting = (row: Workspace | null) => !row || ["starting", "provisioning", "creating"].includes(row.state);
const ended = (row: Workspace | null) => !!row && ["failed", "blocked", "deleting", "deleted"].includes(row.state);
export function taskStatus(row: Workspace | null): { tone: "busy" | "ok" | "idle" | "error"; label: string } {
  switch (row?.state) {
    case "starting": case "provisioning": case "creating": case undefined: return { tone: "busy", label: "Starting" };
    case "ready": case "running": return { tone: "ok", label: "Running" };
    case "pausing": return { tone: "busy", label: "Pausing" };
    case "paused": return { tone: "idle", label: "Paused" };
    case "failed": return { tone: "error", label: "Failed" };
    case "blocked": return { tone: "error", label: "Blocked" };
    default: return { tone: "idle", label: row?.state ?? "Unknown" };
  }
}

/** The frame restores its selected chat from tab storage, so it opens on this task's conversation. */
function frameUrl(row: Workspace | null, workspaceId: string) {
  const account = owner();
  if (!account) return null;
  const frame = `task-${workspaceId}`;
  if (row?.chatId) {
    try { sessionStorage.setItem(`zuse.web.tab.v1:computer:${frame}`, JSON.stringify({ selectedChatId: row.chatId, draftProjectPath: null, rightPanel: null })); } catch { /* The frame opens on its landing instead. */ }
  }
  const url = new URL(location.pathname, location.origin);
  url.searchParams.set(FRAME_PARAM, frame);
  // The chat id can arrive after the task starts; it changes the address so the frame reopens on it.
  if (row?.chatId) url.searchParams.set("task-chat", row.chatId);
  url.hash = `cloud=${encodeURIComponent(JSON.stringify({ workspaceId, accountId: account.accountId, organizationId: account.organizationId }))}`;
  return url.toString();
}

export function CloudTask() {
  const workspaceId = () => (view.route.kind === "cloudTask" ? view.route.workspaceId : "");
  const row = createMemo(() => cloud.workspaces.rows.find(item => item.workspaceId === workspaceId()) ?? null);
  const launch = () => cloud.launches.find(item => item.workspaceId === workspaceId()) ?? null;
  const title = () => (row() ? workspaceLabel(row()!) : launch()?.text.split("\n")[0]) || "Cloud task";
  const repository = () => {
    const project = cloud.context.projects.find(item => item.projectId === row()?.projectId);
    return project?.displayName ?? project?.name ?? launch()?.repository ?? null;
  };
  const status = () => taskStatus(row());
  // Built once per task, so status updates never reload the conversation.
  const src = createMemo(() => frameUrl(row(), workspaceId()));
  // Until the computer is up, poll its state; the conversation appears when it is.
  const poll = setInterval(() => { if (starting(row()) && !cloud.workspaces.loading) void loadWorkspaces(); }, 3000);
  onCleanup(() => clearInterval(poll));
  const popOut = () => {
    const account = owner();
    if (!account) return;
    try { openCloudWorkspace({ workspaceId: workspaceId(), accountId: account.accountId, organizationId: account.organizationId }); }
    catch (error) { toast(error instanceof Error ? error.message : "Could not open this task.", "danger"); }
  };
  return (
    <div class="ct">
      <header class="ct-bar">
        <Show when={!sidebarVisible() || narrowLayout()}>
          <IconButton icon="split-columns" label="Show sidebar" size="sm" iconSize={14} onClick={() => setSidebarVisible(true)} />
        </Show>
        <nav class="ct-crumbs" aria-label="Task">
          <Show when={repository()}>{name => <><span class="ct-repo">{name()}</span><span class="ct-sep">/</span></>}</Show>
          <span class="ct-title">{title()}</span>
        </nav>
        <span class="ct-status" data-tone={status().tone}><span class="ct-dot" aria-hidden="true" />{status().label}</span>
        <span class="ct-spacer" />
        <IconButton icon="history" label="Saved history" size="sm" iconSize={14} onClick={() => void openHistory(workspaceId(), row()?.initialSessionId || null)} />
        <IconButton icon="arrow-up-right" label="Open in a new tab" size="sm" iconSize={14} onClick={popOut} />
      </header>
      <div class="ct-body">
        <Show when={cloud.history.workspaceId === workspaceId()} fallback={
          <Show when={!starting(row())} fallback={
            <div class="ct-start">
              <Show when={launch()?.text}>{text => <div class="ct-message">{text()}</div>}</Show>
              <div class="ct-progress" role="status"><GlyphSpinner box={13} cell={1.5} decorative /><span>Starting a cloud computer{repository() ? ` for ${repository()}` : ""}. The conversation opens here when it's ready.</span></div>
            </div>
          }>
          <Show when={!ended(row()) && src()} fallback={<div class="ct-ended"><Icon name="danger-triangle" size={16} /><p>This task's computer {row()?.state === "blocked" ? "is blocked" : "stopped"}. Its saved history is still available.</p><button type="button" class="ct-link" onClick={() => void openHistory(workspaceId(), row()?.initialSessionId || null)}>View history</button></div>}>
            {url => <iframe class="ct-frame" title={`${title()} conversation`} src={url()} />}
          </Show>
          </Show>
        }>
          <History />
        </Show>
      </div>
    </div>
  );
}

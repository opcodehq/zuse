// Same-origin navigation bridge. Every computer retains an isolated app runtime and RPC client.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { leaveDictation } from "@/features/dictation/dictation";
import { navigate, view } from "@/core/view";
import { composer } from "@/features/composer/drafts";
import { newChat, newProject, selectChat, setArchived } from "@/features/sidebar/actions";
import { closeSidebarUndo, undoSidebarAction, undoToken } from "@/features/sidebar/undo";
import { changeAttention, chatTarget, chatAttentionState, openSnoozeDialog, policyFor } from "@/features/sidebar/attention";
import { cloudActivityEntries } from "@/features/sidebar/cloud-activity";
import { openCloud } from "@/features/plugins-cloud";
import { archiveWorkspace } from "@/features/plugins-cloud/cloud/state";
import { diffFor } from "@/features/sidebar/diffs";
import { harnessOf } from "@/features/sidebar/model";
import { workspace, ownedPullRequests, linkedPrCounts } from "@/features/workspace/store";
import { setPinned, placePin, pinnedIds } from "@/features/sidebar/pins";
import { stateOf, type AttentionRequest } from "@/core/attention-model";
import { nextActivityWake } from "@/features/sidebar/activity";
import { now, refreshClock } from "@/features/sidebar/util";
import { projectKey as localProjectKey, activityBuckets } from "@/features/sidebar/model";
import { hasUnsavedFiles } from "@/features/workspace/files/model";
import { createEffect, createRoot, createSignal } from "solid-js";
import { applyComputerSnapshot, computers, frameId, inComputerFrame, multiMode, type Snapshot } from "./model";
const attentionTarget = (id: string) => id.startsWith("cloud:") ? { kind: "cloudWorkspace" as const, workspaceId: id.slice(6) } : chatTarget(id);
export type ComputerAction = { kind: "navigate"; route: "plugins" | "pullRequests" | "chat" } | { kind: "cloudLaunch" } | { kind: "leave" } | { kind: "snoozeDialog"; chat: string } | { kind: "drop"; chat: string; shelf: "pinned" | "active" | "settled"; after?: string; before?: string } | { kind: "undo"; token: number } | { kind: "attention"; chat: string; request: AttentionRequest } | { kind: "pin"; chat: string; pinned: boolean } | { kind: "chat"; chat: string } | { kind: "new"; project?: string } | { kind: "newProject" } | { kind: "settings"; section?: string } | { kind: "archive"; chat: string; archived: boolean };
export type GlobalKey = { kind: "undo" } | { kind: "search" } | { kind: "cycle"; forward: boolean } | { kind: "jump"; slot: number } | { kind: "sidebar" };
let keyHandler: ((key: GlobalKey) => void) | null = null;
export function registerGlobalKeys(handler: (key: GlobalKey) => void) { keyHandler = handler; }
export function dispatchComputerAction(action: ComputerAction) {
  if (action.kind === "undo") { if (undoToken() === action.token) undoSidebarAction(); }
  else if (action.kind === "navigate") navigate({ kind: action.route });
  else if (action.kind === "cloudLaunch") openCloud("chats");
  else if (action.kind === "leave") leaveDictation();
  else if (action.kind === "attention") { const target = attentionTarget(action.chat); if (target) changeAttention(target, action.request); }
  else if (action.kind === "snoozeDialog") { const target = attentionTarget(action.chat); if (target) openSnoozeDialog(target); }
  else if (action.kind === "drop") {
    const target = attentionTarget(action.chat);
    if (action.shelf === "settled") { if (target) void changeAttention(target, { mode: "settled" }); }
    else {
      if (target && stateOf(policyFor(target), Date.now()).mode !== "active") void changeAttention(target, { mode: "active" });
      if (action.shelf === "pinned") {
        if (!pinnedIds().includes(action.chat)) setPinned(action.chat, true);
        if (action.after || action.before) placePin(action.chat, action.after ?? null, action.before ?? null);
      } else setPinned(action.chat, false);
    }
  }
  else if (action.kind === "pin") setPinned(action.chat, action.pinned);
  else if (action.kind === "chat") { if (state.chats[action.chat]) selectChat(action.chat); }
  else if (action.kind === "new") {
    const space = action.project ? state.spaces[action.project] : undefined;
    newChat(space ? localProjectKey(space) : undefined);
  } else if (action.kind === "newProject") newProject();
  else if (action.kind === "settings") navigate({ kind: "settings", section: action.section });
  else if (action.kind === "archive") { if (action.chat.startsWith("cloud:")) { if (action.archived) archiveWorkspace(action.chat.slice(6)); } else if (state.chats[action.chat]) setArchived(action.chat, action.archived); }
}
let sharedUndoToken = 0;
function globalKey(event: KeyboardEvent): GlobalKey | null {
  const mod = /Mac|iPhone|iPad/.test(navigator.platform) ? event.metaKey : event.ctrlKey;
  if (mod && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "z" && (undoToken() > 0 || sharedUndoToken > 0 || (!inComputerFrame() && computers().some(computer => (computer.snapshot?.undoToken ?? 0) > 0)))) return { kind: "undo" };
  if (mod && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "k") return { kind: "search" };
  if (event.ctrlKey && event.key === "Tab" && !event.altKey && !event.metaKey) return { kind: "cycle", forward: !event.shiftKey };
  if (mod && !event.shiftKey && /^[1-9]$/.test(event.key)) return { kind: "jump", slot: Number(event.key) - 1 };
  if (mod && !event.shiftKey && event.key.toLowerCase() === "b") return { kind: "sidebar" };
  return null;
}
let installed = false;
export function installComputerBridge() {
  if (installed) return;
  installed = true;
  const frame = frameId();
  window.addEventListener("message", event => {
    if (inComputerFrame() && event.source === parent && event.origin === location.origin && event.data?.type === "zuse.computer.undo-window" && event.data.frame === frame) {
      sharedUndoToken = Number.isFinite(event.data.token) ? event.data.token : 0;
      return;
    }
    if (inComputerFrame() && event.source === parent && event.origin === location.origin && event.data?.type === "zuse.computer.undo-close" && event.data.frame === frame) {
      if (Number.isFinite(event.data.token)) closeSidebarUndo(event.data.token);
      return;
    }
    if (!inComputerFrame() || event.source !== parent || event.origin !== location.origin || event.data?.type !== "zuse.computer.action" || event.data.frame !== frame) return;
    const action = event.data.action;
    if (action && ["chat", "new", "newProject", "settings", "archive", "attention", "pin", "undo", "snoozeDialog", "drop", "cloudLaunch", "leave", "navigate"].includes(action.kind)) dispatchComputerAction(action as ComputerAction);
  });
  window.addEventListener("keydown", event => {
    if (!inComputerFrame() && !multiMode()) return;
    const key = globalKey(event);
    if (!key) return;
    event.preventDefault(); event.stopImmediatePropagation();
    if (inComputerFrame()) parent.postMessage({ type: "zuse.computer.key", frame, key }, location.origin);
    else keyHandler?.(key);
  }, true);
  const [catalog, setCatalog] = createSignal<Snapshot["catalog"]>();
  let catalogBusy = false;
  const refreshCatalog = async () => {
    const subject = ((state.account?.user ?? {}) as { id?: string }).id;
    if (!subject || state.connection.kind !== "connected" || catalogBusy || document.hidden || location.hash.startsWith("#cloud=")) return;
    const epoch = state.epoch;
    catalogBusy = true;
    try {
      const reply = await rpc.call<{ environments: { environmentId: string }[] }>(M.LIST_ACCOUNT_ENVIRONMENTS);
      if (state.epoch === epoch && ((state.account?.user ?? {}) as { id?: string }).id === subject) setCatalog({ subject, environments: reply.environments.map(value => value.environmentId) });
    } catch { /* A failed read never removes a saved computer. */ }
    finally { catalogBusy = false; }
  };
  setInterval(() => void refreshCatalog(), 60_000);
  let activityWake: ReturnType<typeof setTimeout> | undefined;
  createRoot(() => {
    createEffect(() => [state.connection.kind, state.epoch, ((state.account?.user ?? {}) as { id?: string }).id] as const, () => { void refreshCatalog(); });
    createEffect(() => {
      const device = state.localDeviceId ? state.devices[state.localDeviceId] : undefined;
      const subject = ((state.account?.user ?? {}) as { id?: string }).id;
      const { buckets, status } = activityBuckets(now(), null, true);
      const activity = Object.entries(buckets).flatMap(([shelf, rows]) => rows.map(({ chat, rank }) => {
        const attention = chatAttentionState(chat.id);
        return { id: chat.id, shelf: shelf as import("@/core/activity-model").Shelf, rank, status: status.get(chat.id) ?? "idle", until: attention.mode === "snoozed" ? attention.until : undefined };
      }));
      const cloudRows = cloudActivityEntries(now(), true);
      const snapshot: Snapshot = {
        activity, cloudActivity: cloudRows,
        rowMetadata: Object.fromEntries([...Object.values(state.chats).map(chat => {
          const pr = ownedPullRequests(chat.id)[0] ?? workspace.changeRequests[chat.id]?.changeRequest;
          return [chat.id, { provider: harnessOf(chat) ?? undefined, pullRequest: pr ? { number: pr.number, url: pr.url, state: pr.state } : undefined, ...diffFor(chat) }];
        }), ...cloudRows.map(row => {
          const pr = workspace.ownedPullRequests.find(pr => pr.workspaceId === row.workspaceId);
          return [row.id, { provider: row.provider, pullRequest: pr ? { number: pr.number, url: pr.url, state: pr.state } : undefined, ...linkedPrCounts(workspace.ownedPullRequests.filter(pr => pr.workspaceId === row.workspaceId)) }];
        })]),
        activityWakeAt: nextActivityWake(Date.now()), undoToken: undoToken(),
        deviceId: state.localDeviceId, label: device?.name ?? "", connected: state.connection.kind === "connected", synced: state.workspaceSynced,
        selected: view.selectedChatId, spaces: Object.values(state.spaces), chats: Object.values(state.chats), sessions: state.sessions,
        dirty: hasUnsavedFiles() || Object.values(composer.drafts).some(draft => !!draft.text.trim()) || Object.values(composer.attachments).some(items => items.length > 0),
        catalog: catalog()?.subject === subject ? catalog() : undefined,
      };
      return JSON.stringify(snapshot);
    }, text => {
      const snapshot = JSON.parse(text) as Snapshot;
      clearTimeout(activityWake);
      if (snapshot.activityWakeAt !== null && snapshot.activityWakeAt !== undefined) activityWake = setTimeout(refreshClock, Math.max(0, snapshot.activityWakeAt - Date.now()) + 50);
      if (inComputerFrame()) parent.postMessage({ type: "zuse.computer.snapshot", frame, snapshot }, location.origin);
      else applyComputerSnapshot("primary", snapshot);
    });
  });
}

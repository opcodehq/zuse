import { createSignal, Show } from "solid-js";
import { List } from "@/features/sidebar/List";
import { Dialogs } from "@/features/sidebar/Dialogs";
import { layout } from "@/features/sidebar/model";
import { setOption } from "@/features/sidebar/prefs";
import { draftFor, setDraft, discardDraft } from "@/features/composer/drafts";
import { cloud, loadContext, loadWorkspaces, archiveWorkspace, launch, dismissLaunch } from "@/features/plugins-cloud/cloud/state";
import { M } from "@/core/methods";
import "@/features/sidebar/sidebar.css";
import { render } from "@solidjs/web";
import { rpc } from "@/core/connection";
import { setState, state } from "@/core/store";
import { setArchived } from "@/features/sidebar/actions";
import { changeAttention, chatAttentionState, attentionEntries } from "@/features/sidebar/attention";
import { acceptPreferences, preferencesToken, attentionReady } from "@/features/sidebar/pins";
import type { AttentionPolicy, AttentionTarget } from "@/core/attention-model";
import { undoExpires } from "@/features/sidebar/undo";
import { isArchived } from "@/features/sidebar/overlay";
import { ToastRegion } from "@/ui/primitives";
import { MultiComputerShell } from "@/features/connection/multi/MultiComputerShell";
import { notePrimaryRecipe, addRecipe, inComputerFrame, frameId } from "@/features/connection/multi/model";
import { installComputerBridge } from "@/features/connection/multi/bridge";
import "@/ui/tokens.css";
import "@/ui/primitives.css";
import "@/shell/shell.css";

document.documentElement.style.height = "100%";
document.body.style.cssText = "height:100%;margin:0";
document.querySelector<HTMLElement>("#app")!.style.height = "100%";

const device = inComputerFrame() ? frameId()! : "home";
const calls: unknown[] = [];
const [showList, setShowList] = createSignal(false);
let staleCloudReads = false;
let cloudRows = [{ workspaceId: "cloud-workspace", chatId: "cloud-session", initialSessionId: "cloud-session", projectId: "cloud-project", branch: "cloud-feature", title: "Cloud review", state: "paused", desiredState: "paused", statusCode: "", revision: 1, createdAt: Date.now(), updatedAt: Date.now() }];
let preferences = { revision: 1, initialized: true, synced: false, pinnedSessionIds: [] as string[], sections: [], attention: [] as { target: AttentionTarget; policy: AttentionPolicy }[], zapperBindings: [] };
Object.defineProperty(rpc, "connected", { get: () => true });
rpc.call = async (_method, params) => {
  calls.push(params);
  if (_method === M.CLOUD_CONTEXT) return { accountId: "fixture-account", organizationId: null, projects: [{ projectId: "cloud-project", displayName: "Cloud repository", repositoryIdentity: "github.com/example/cloud" }], agentCatalog: { providers: [] } } as never;
  if (_method === M.CLOUD_WORKSPACES) return { accountId: "fixture-account", organizationId: null, workspaces: staleCloudReads ? cloudRows.map(row => ({ ...row, state: "paused", desiredState: "paused", revision: 1 })) : cloudRows } as never;
  if (_method === M.CLOUD_CREATE) throw new Error("Fixture launch failure");
  if (_method === M.CLOUD_ARCHIVE || _method === M.CLOUD_UNARCHIVE) {
    const id = (params as { workspaceId: string }).workspaceId;
    cloudRows = cloudRows.map(row => row.workspaceId === id ? { ...row, revision: row.revision + 1, state: _method === M.CLOUD_ARCHIVE ? "archived" : "paused", desiredState: _method === M.CLOUD_ARCHIVE ? "archived" : "paused" } : row);
    return { accountId: "fixture-account", organizationId: null, workspace: cloudRows.find(row => row.workspaceId === id) } as never;
  }
  const action = params as { op: string; chatId: string; archived: boolean };
  if (action.op === "setChatArchived") setState(draft => { draft.chats[action.chatId]!.archived = action.archived; });
  if (action.op === "changeAttention") {
    const { change } = params as { change: { target: AttentionTarget; policy: AttentionPolicy; expectedChangeId: string | null } };
    const current = preferences.attention.find(entry => JSON.stringify(entry.target) === JSON.stringify(change.target));
    if ((current?.policy.changeId ?? null) !== change.expectedChangeId) throw new Error("attention.conflict");
    preferences = { ...preferences, revision: preferences.revision + 1, attention: [...preferences.attention.filter(entry => JSON.stringify(entry.target) !== JSON.stringify(change.target)), { target: change.target, policy: change.policy }] };
    return { sidebarPreferences: preferences } as never;
  }
  if (action.op === "changeSidebarPin") {
    const { change } = params as { change: { action: "pin" | "unpin" | "move"; sessionId: string; before?: string; after?: string } };
    const ids = preferences.pinnedSessionIds.filter(id => id !== change.sessionId);
    if (change.action !== "unpin") { const before = change.before ? ids.indexOf(change.before) : -1; const after = change.after ? ids.indexOf(change.after) : -1; ids.splice(before >= 0 ? before : after >= 0 ? after + 1 : ids.length, 0, change.sessionId); }
    preferences = { ...preferences, revision: preferences.revision + 1, pinnedSessionIds: ids };
    return { sidebarPreferences: preferences } as never;
  }
  return {} as never;
};
setState(draft => {
  const id = inComputerFrame() ? "same-id" : "regular";
  draft.chats = { [id]: { id, deviceId: device, archived: false, title: inComputerFrame() ? "Newer remote" : "Regular thread", createdAt: "2026-01-02T00:00:00Z" } };
  draft.localDeviceId = device;
  draft.devices = { [device]: { id: device, name: inComputerFrame() ? "Server" : "Home", platform: "linux", capabilities: ["thread-attention.v1"], lastSeenAt: new Date().toISOString() } };
  draft.connection = { kind: "connected" };
  draft.zappersReady = true;
  draft.workspaceSynced = true;
});
queueMicrotask(() => acceptPreferences(preferences, preferencesToken()));
if (inComputerFrame()) {
  installComputerBridge();
  render(() => <main>Remote computer fixture<ToastRegion /></main>, document.querySelector("#app")!);
} else {
  Object.assign(window, { fixture: {
    debug: () => ({ calls, entries: attentionEntries(), preferences, token: preferencesToken(), expires: undoExpires() }),
    attentionReady,
    attention: (mode: "snoozed" | "settled") => changeAttention({ kind: "thread", threadId: "regular" }, mode === "snoozed" ? { mode, until: new Date(Date.now() + 3600000).toISOString() } : { mode }),
    attentionState: () => chatAttentionState("regular").mode,
    archive: () => setArchived("regular", true),
    archived: () => isArchived(state.chats.regular!),
    draftClear: async () => { setDraft("regular", { text: "Recover this draft", mentions: [], skills: [] }); await new Promise(resolve => setTimeout(resolve, 0)); discardDraft("regular"); },
    draftText: () => draftFor("regular").text,
    activity: async () => {
      setOption("layout", "activity"); setOption("collapsedShelves", []);
      setShowList(true);
      setState(draft => { draft.chats = Object.fromEntries(Array.from({ length: 40 }, (_, index) => { const id = `settled-${String(index).padStart(2, "0")}`; return [id, { id, deviceId: device, title: `Settled ${index}`, archived: false, createdAt: "2026-01-01T00:00:00Z" }]; })); });
      await new Promise(resolve => setTimeout(resolve, 0));
      preferences = { ...preferences, revision: preferences.revision + 1, attention: Object.keys(state.chats).map(id => ({ target: { kind: "thread" as const, threadId: id }, policy: { mode: "settled" as const, changeId: id } })) };
      acceptPreferences(preferences, preferencesToken());
    },
    visibleRows: () => layout({ at: Date.now(), query: "", dragging: false }).items.filter(item => item.kind === "row" || item.kind === "cloud").length,
    cloud: async () => {
      setState(draft => { draft.account = { user: { id: "fixture-account", email: "fixture@example.test" } }; draft.accountEpoch = draft.epoch; });
      await Promise.resolve(); acceptPreferences(preferences, preferencesToken());
      await loadContext(); await loadWorkspaces();
    },
    cloudArchive: () => archiveWorkspace("cloud-workspace"),
    working: (running: boolean) => {
      setState(draft => { draft.sessions = running ? { "same-id": { chatId: "same-id", deviceId: device, status: "working", startedAt: new Date().toISOString(), updatedAt: new Date().toISOString() } } : {}; });
    },
    singleCloud: () => { setShowList(true); },
    staleCloudList: async () => { staleCloudReads = true; await loadWorkspaces(); },
    pendingCloud: () => launch({ project: { projectId: "cloud-project", providerId: "fixture", displayName: "Cloud repository" }, agent: "mock", model: "fixture", branch: "", runtimeMode: "approval-required", text: "Prepare deployment" }),
    dismissPending: () => { const row = cloud.launches[0]; if (row) dismissLaunch(row.key); },
    cloudState: () => cloud.workspaces.rows.find(row => row.workspaceId === "cloud-workspace")?.state,
    multi: () => {
      setShowList(false); setOption("collapsedShelves", ["working", "snoozed", "settled"]);
      notePrimaryRecipe({ kind: "owner" });
      const remote = addRecipe({ kind: "paired", pairId: "a".repeat(32) }, "Server");
      void remote;
      setState(draft => { draft.chats = { "same-id": { id: "same-id", title: "Earlier local", deviceId: "home", archived: false, createdAt: "2026-01-01T00:00:00Z" } }; });
      installComputerBridge();
    },
  } });
  render(() => <MultiComputerShell><main><button id="archive" onClick={() => setArchived("regular", true)}>Archive regular thread</button><textarea id="editor" aria-label="Draft" value="Keep this draft" /><Show when={showList()}><div class="sb" style={{ height: "380px", display: "flex" }}><List /></div></Show><Dialogs /><ToastRegion /></main></MultiComputerShell>, document.querySelector("#app")!);
}

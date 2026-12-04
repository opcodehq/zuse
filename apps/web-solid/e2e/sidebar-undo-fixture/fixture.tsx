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
let preferences = { revision: 1, initialized: true, synced: false, pinnedSessionIds: [] as string[], sections: [], attention: [] as { target: AttentionTarget; policy: AttentionPolicy }[], zapperBindings: [] };
Object.defineProperty(rpc, "connected", { get: () => true });
rpc.call = async (_method, params) => {
  calls.push(params);
  const action = params as { op: string; chatId: string; archived: boolean };
  if (action.op === "setChatArchived") setState(draft => { draft.chats[action.chatId]!.archived = action.archived; });
  if (action.op === "changeAttention") {
    const { change } = params as { change: { target: AttentionTarget; policy: AttentionPolicy; expectedChangeId: string | null } };
    const current = preferences.attention.find(entry => JSON.stringify(entry.target) === JSON.stringify(change.target));
    if ((current?.policy.changeId ?? null) !== change.expectedChangeId) throw new Error("attention.conflict");
    preferences = { ...preferences, revision: preferences.revision + 1, attention: [{ target: change.target, policy: change.policy }] };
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
    multi: () => {
      notePrimaryRecipe({ kind: "owner" });
      const remote = addRecipe({ kind: "paired", pairId: "a".repeat(32) }, "Server");
      void remote;
      setState(draft => { draft.chats = { "same-id": { id: "same-id", title: "Earlier local", deviceId: "home", archived: false, createdAt: "2026-01-01T00:00:00Z" } }; });
      installComputerBridge();
    },
  } });
  render(() => <MultiComputerShell><main><button id="archive" onClick={() => setArchived("regular", true)}>Archive regular thread</button><textarea id="editor" aria-label="Draft" value="Keep this draft" /><ToastRegion /></main></MultiComputerShell>, document.querySelector("#app")!);
}

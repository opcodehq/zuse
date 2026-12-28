// The app over stand-in replies, for secret-references.mjs. `window.references` changes what 1Password answers and
// lists what the page sent.
import { setHostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { setState, state } from "@/core/store";
import { setView } from "@/core/view";
import { openDetail, openServerSetup } from "@/features/plugins-cloud/plugins/state";
import { App } from "@/shell/App";
import "@/shell/shell.css";
import "@/shell/theme";
import "@/ui/primitives.css";
import "@/ui/tokens.css";
import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { pageReply } from "../all-pages/data";

type Row = Record<string, unknown>;
const DEVICE = "studio";
const sent: { method: string; params: Row }[] = [];
/** What a check answers; `hold` leaves it unanswered. */
let answer: Row = {};
let hold = false;
let refuseSecret: string | null = null;
let endpoints: Row[] = [];
let claude: Row = { hasKey: false, saved: false, enabled: false };

const replies: Record<string, (params: Row) => unknown> = {
  [M.CHECK_SECRET_REFERENCE]: () => (hold ? new Promise(() => {}) : answer),
  [M.LIST_INFERENCE_ENDPOINTS]: () => endpoints,
  [M.SAVE_INFERENCE_ENDPOINT]: ({ apiKey, ...params }) => (endpoints = [{ ...params, id: params.id ?? "e1", hasKey: true, secretReference: apiKey, models: [{ id: "glm-5", label: "GLM 5", contextWindowTokens: 128000 }] }]),
  [M.GET_CLAUDE_CONNECTION]: () => claude,
  [M.SET_CLAUDE_CONNECTION]: ({ baseUrl, apiKey }) => (claude = { baseUrl, hasKey: true, secretReference: apiKey, saved: true, enabled: true, health: "connected" }),
  [M.SET_CUSTOM_ACP_AGENT]: () => ({ revision: 2, agents: [] }),
  [M.SUBMIT_PRIVATE_SECRET]: () => {
    if (refuseSecret) throw new RpcError(refuseSecret);
    return { ok: true };
  },
};
Object.assign(rpc, {
  call: async (method: string, params: Row = {}) => {
    sent.push({ method, params });
    const reply = replies[method]?.(params) ?? pageReply(method);
    if (reply === undefined) throw new Error("The stand-in has no answer for this");
    return structuredClone(await reply);
  },
  subscribe: (method: string, _params: unknown, onItem: (value: unknown) => void) => {
    if (method === M.WATCH_DOC_MESSAGES) {
      const question = { id: "private-secret:token", header: "Deploy token", question: "The agent needs a token to publish the preview.", options: [] };
      queueMicrotask(() => onItem({ reset: [
        { id: "ask", role: "user", createdAt: 1, deviceId: DEVICE, status: "complete", parts: [{ kind: "text", id: "t", text: "Publish a preview of the storefront" }] },
        { id: "card", role: "assistant", createdAt: 2, deviceId: DEVICE, status: "streaming", parts: [{ kind: "text", id: "t", text: "The preview is built. I need a deploy token to publish it." }, { kind: "input", id: "i", requestId: "r1", questions: [question], resolved: false }] },
      ] }));
    }
    return { cancel() {} };
  },
});

setHostedBrowser(false);
setState(draft => {
  draft.connection = { kind: "connected" };
  draft.workspaceSynced = true;
  draft.account = { user: { id: "page-fixture", name: "Developer", email: "developer@example.invalid" } };
  draft.accountEpoch = draft.epoch;
  draft.localDeviceId = DEVICE;
  draft.devices[DEVICE] = { id: DEVICE, name: "Studio", lastSeenAt: new Date().toISOString(), capabilities: ["secret-references-v1"] } as (typeof draft.devices)[string];
  draft.harnesses = [{ id: "claude-code", name: "Claude Code", installed: true, enabled: true }];
  draft.chats.chat = { id: "chat", title: "Publish a preview", deviceId: DEVICE, archived: false, createdAt: "", cwd: "/workspace/storefront", config: { harness: "claude-code", sandbox: "auto" } };
});
Object.assign(window, { references: {
  sent: (method: string) => sent.filter(call => call.method === method).map(call => call.params),
  answer: (next: Row) => { answer = next; hold = false; },
  hold: () => { hold = true; },
  refuseSecret: (text: string | null) => { refuseSecret = text; },
  capable: (yes: boolean) => { setState(draft => { draft.devices[DEVICE]!.capabilities = yes ? ["secret-references-v1"] : []; }); flush(); },
  theme: (theme: "light" | "dark") => { setView(draft => { draft.preferences.theme = theme; }); flush(); },
  providers: () => { setView(draft => { draft.route = { kind: "settings", section: "providers" }; }); flush(); },
  server: () => { setView(draft => { draft.route = { kind: "plugins" }; }); openDetail(null); flush(); openServerSetup(); flush(); },
  chat: () => { setView(draft => { draft.route = { kind: "chat" }; draft.selectedChatId = "chat"; }); flush(); },
  ready: () => !!state.localDeviceId,
} });
render(() => <App />, document.getElementById("root")!);

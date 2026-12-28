// The app over stand-in replies, for pasted-keys.mjs. `window.keys` changes what the computer answers and lists what
// the page sent.
import { setHostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { setState } from "@/core/store";
import { setView } from "@/core/view";
import { loadDetector } from "@/features/composer/sensitive/wasm";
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
let storageError: string | null = null;
let files = 0;
let detector = "loading";
let show: ((value: unknown) => void) | undefined;

const message = (id: string, role: string, text: string) => ({ id, role, createdAt: Date.now(), deviceId: DEVICE, status: "complete", parts: [{ kind: "text", id: "t", text }] });
const replies: Record<string, (params: Row) => unknown> = {
  [M.STORE_PASTED_KEY]: () => {
    if (storageError) throw new RpcError(storageError);
    return { path: `/home/dev (work)/.zuse/pasted-keys/${String(++files).padStart(32, "0")}` };
  },
  [M.QUEUE_COMMAND]: params => {
    const command = params.command as { request?: { prompt: string } };
    if (command.request) show?.({ reset: [message("a", "user", command.request.prompt), message("b", "assistant", "Signed in. The last three deploys are healthy.")] });
    return {};
  },
};
Object.assign(rpc, {
  call: async (method: string, params: Row = {}) => {
    sent.push({ method, params });
    const reply = replies[method]?.(params) ?? pageReply(method);
    if (reply === undefined) throw new Error("The stand-in has no answer for this");
    return structuredClone(reply);
  },
  subscribe: (method: string, _params: unknown, onItem: (value: unknown) => void) => {
    if (method === M.WATCH_DOC_MESSAGES) {
      show = onItem;
      queueMicrotask(() => onItem({ reset: [message("q", "user", "Which scripts deploy the storefront?"), message("r", "assistant", "`npm run deploy` publishes the site, and `npm run release` publishes the package.")] }));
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
  draft.devices[DEVICE] = { id: DEVICE, name: "Studio", lastSeenAt: new Date().toISOString(), capabilities: ["pasted-keys-v1"] } as (typeof draft.devices)[string];
  draft.harnesses = [{ id: "claude-code", name: "Claude Code", installed: true, enabled: true }];
  draft.chats.chat = { id: "chat", title: "Check the last deploys", deviceId: DEVICE, archived: false, createdAt: "", cwd: "/workspace/storefront", config: { harness: "claude-code", sandbox: "auto" } };
});
setView(draft => { draft.selectedChatId = "chat"; });
void loadDetector().then(() => { detector = "ready"; }, error => { detector = String(error); });
Object.assign(window, { keys: {
  detector: () => detector,
  sent: (method: string) => sent.filter(call => call.method === method).map(call => call.params),
  storageError: (text: string | null) => { storageError = text; },
  capable: (yes: boolean) => { setState(draft => { draft.devices[DEVICE]!.capabilities = yes ? ["pasted-keys-v1"] : []; }); flush(); },
  theme: (theme: "light" | "dark") => { setView(draft => { draft.preferences.theme = theme; }); flush(); },
  /** A paste as the browser reports it; false when the page leaves it to the browser. */
  paste: (text: string) => {
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", text);
    const event = new ClipboardEvent("paste", { clipboardData, bubbles: true, cancelable: true });
    document.querySelector(".cmp-input")!.dispatchEvent(event);
    return event.defaultPrevented;
  },
} });
render(() => <App />, document.getElementById("root")!);

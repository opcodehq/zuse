// A chat on a person's own computer, over stand-in replies: its computer goes back to an earlier message and returns.
// `window.computer` changes what it answers and lists what was asked.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { setState } from "@/core/store";
import { setView } from "@/core/view";
import { App } from "@/shell/App";
import "@/shell/shell.css";
import "@/shell/theme";
import "@/ui/primitives.css";
import "@/ui/tokens.css";
import { render } from "@solidjs/web";
import { flush } from "solid-js";

type Row = Record<string, unknown>;
const NOTES = "/data/uploads/ab12cd34-cart-notes.md";
const at = Date.parse("2026-12-28T09:30:00Z");
const text = (id: string, role: string, value: string, minute: number) => ({ id, role, parts: [{ kind: "text", id: `${id}-text`, text: value }], createdAt: at + minute * 60_000, deviceId: "mac", status: "complete" });
const conversation = [
  text("m1", "user", "The cart total is wrong when a discount code is used. Can you find out why?", 0),
  text("m2", "assistant", "The total adds the shipping cost before it takes the discount off, so the code also discounts shipping.\n\nI can change the order in `cart/total.ts`, or keep it and show the discount per line.", 2),
  text("m3", "user", `Change the order, and follow [cart-notes.md](zuse-attachment:1) for the rounding.\n\nAttached images (local files, read them with your tools):\n- ${NOTES}`, 5),
  text("m4", "assistant", "Done. The discount now comes off before shipping is added, and each line rounds to the nearest cent.\n\nI also changed the receipt email and added three tests.", 9),
];

const computer = {
  preview: { stopsWork: false, files: { state: "unchanged" } } as Row,
  fail: null as string | null,
  /** Holds every answer back until it is set to false. */
  slow: false,
  /** The files of sent messages are gone. */
  lostFiles: false,
  asked: [] as { method: string; params: Row }[],
};
let shown = conversation;
let mark: Row | null = null;
let publish: (() => void) | undefined;

async function call(method: string, params: Row = {}) {
  if (method === M.READ_ATTACHMENT_CHUNK && computer.lostFiles) throw new Error("attachment not found");
  if (method === M.READ_ATTACHMENT_CHUNK) return { name: "cart-notes.md", mimeType: "text/markdown", data: btoa("Round half up."), nextOffset: 14, done: true };
  if (method === M.UPLOAD_COMMIT) return { path: `/data/uploads/${String(params.uploadId)}-${String(params.fileName)}` };
  if (method === M.UPLOAD_CHUNK) return {};
  const rewinds = [M.PREVIEW_REWIND, M.REWIND_CHAT, M.UNDO_REWIND] as string[];
  if (!rewinds.includes(method)) throw new Error(`The stand-in computer has no ${method}`);
  computer.asked.push({ method, params });
  while (computer.slow) await new Promise(done => setTimeout(done, 20));
  if (computer.fail) throw new Error(computer.fail);
  if (method === M.PREVIEW_REWIND) return structuredClone(computer.preview);
  if (method === M.REWIND_CHAT) {
    const from = shown.findIndex(entry => entry.id === params.messageId);
    const gone = shown.slice(from);
    shown = shown.slice(0, from);
    mark = { id: params.rewindId, after: shown.at(-1)?.id, removed: gone.filter(entry => entry.role === "user").length, files: params.restoreFiles };
  } else {
    shown = conversation;
    mark = null;
  }
  publish?.();
  return {};
}
const subscribe = (method: string, _: unknown, onItem: (value: unknown) => void) => {
  if (method === M.WATCH_DOC_MESSAGES) {
    publish = () => { onItem(structuredClone({ reset: shown, contextUsage: null, rewind: mark })); flush(); };
    queueMicrotask(publish);
  }
  return { cancel: () => {} };
};
Object.assign(rpc, { call, subscribe });

setState(draft => {
  draft.connection = { kind: "connected" };
  draft.workspaceSynced = true;
  draft.localDeviceId = "mac";
  draft.devices = { mac: { id: "mac", name: "Studio Mac", platform: "darwin", lastSeenAt: new Date().toISOString(), capabilities: ["message-rewind-v1"] } };
  draft.chats = { chat1: { id: "chat1", deviceId: "mac", title: "Fix the cart total", archived: false, cwd: "/work/storefront", createdAt: new Date(at).toISOString(), config: { harness: "claude-code", model: "claude-opus-5-6", sandbox: "workspace-write" } } };
});
setView(draft => { draft.selectedChatId = "chat1"; draft.route = { kind: "chat" }; });
flush();
Object.assign(window, { computer, answer: (change: Row) => Object.assign(computer, change), change: (update: Row) => { setState(draft => { Object.assign(draft.chats["chat1"]!, update); }); flush(); }, say: (value: string) => { shown = [...shown, text(`n${shown.length}`, "user", value, 20)]; publish?.(); } });
render(() => <App />, document.getElementById("root")!);

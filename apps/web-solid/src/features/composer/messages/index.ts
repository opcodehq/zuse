// The open cloud workspace's messages, for the composer, its tray and the transcript.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { SessionMessageEntry } from "@/core/protocol";
import type { RpcClient } from "@/core/rpc";
import { state } from "@/core/store";
import { view as page } from "@/core/view";
import { cloudController, MESSAGES } from "@/features/connection/cloud";
import { createEffect, createRoot, createStore, untrack } from "solid-js";
import { deleteAttachments, loadAttachments } from "../attachmentStore";
import { cloudParams, openCloud } from "../cloudTarget";
import { digest, startProgress, uploadFiles } from "../cloudUpload";
import type { QueuedMessage } from "../queueEdit";
import { onItsWay, queuedRecords, type Content, type Reply, type SettingsPick, type Verb } from "./contract";
import { Outbox, OUTBOX, type Port, type Row, type View } from "./outbox";

export type { Row } from "./outbox";

const NOTHING: View = { records: [], sending: [], settings: null, pick: null };
const [views, setViews] = createStore<Record<string, View>>({});
export const conversation = (chatId: string | null | undefined): View => (chatId && views[chatId]) || NOTHING;

/** Puts a message the cloud didn't take back in the composer. `why` is empty when the person cancelled it. */
let handBack: (row: Row, why: string) => void = () => {};
/** The messages with files of their own: the files while this page lives, null when only the attachment store has them. */
const held = new Map<string, { id: string; name: string; file: Blob }[] | null>();
/** Where a sent message's files wait in the attachment store. */
export const fileKey = (messageId: string) => `outbox:${messageId}`;

const link = (): RpcClient | null => untrack(() => cloudController() ?? (state.connection.kind === "connected" ? rpc : null));
const waiting = new Set<() => void>();
const key = () => `${OUTBOX}${openCloud!.accountId}:${openCloud!.organizationId ?? ""}`;
/** A conversation as the outbox names it: any workspace of the account, then the chat. */
const at = (chatId: string) => `${openCloud!.workspaceId}/${chatId}`;
const of = (conversation: string) => { const cut = conversation.indexOf("/"); return { ...cloudParams({ ...openCloud!, workspaceId: conversation.slice(0, cut) }), sessionId: conversation.slice(cut + 1) }; };
const chatOf = (conversation: string) => conversation.slice(conversation.indexOf("/") + 1);
/** The controller hands the server's answer on as it is: a receipt, a refusal, or an error for anything else. */
const answer = ({ receipt, refusal }: { receipt?: unknown; refusal?: unknown }): Reply => (receipt ? { status: 200, body: receipt } : { status: refusal ? 409 : 0, body: refusal });
const call = <T>(method: string, params: Record<string, unknown>, timeoutMs?: number) => {
  const to = link();
  return to ? to.call<T>(method, params, timeoutMs ? { timeoutMs } : undefined) : Promise.reject(new Error("not connected"));
};

const port: Port = {
  online: () => !!link(),
  whenOnline: () => (link() ? Promise.resolve() : new Promise(resolve => waiting.add(resolve))),
  submit: async (chatId, bytes) => answer(await call(MESSAGES.submit, { ...of(chatId), submit: JSON.parse(bytes) })),
  act: async (chatId, messageId, bytes) => answer(await call(MESSAGES.act, { ...of(chatId), messageId, act: JSON.parse(bytes) })),
  read: async (chatId, since) => ({ status: 200, body: await call(MESSAGES.read, { ...of(chatId), ...(since === null ? {} : { since }) }) }),
  upload: async row => {
    const stored = held.get(row.messageId) ?? (await loadAttachments()).filter(file => file.key === fileKey(row.messageId));
    const files = await Promise.all(row.files.map(async id => {
      const file = stored.find(item => item.id === id);
      if (!file) throw { status: 409, body: { reason: "file-missing", code: "file_not_on_this_device" } } satisfies Reply;
      return { uploadId: id.replace(/-/g, ""), name: file.name, file: file.file, sha256: await digest(file.file) };
    }));
    const assets = await uploadFiles(async (method, params, timeoutMs) => (await call<{ data?: unknown } | null>(M.CLOUD_TASK_ASSET, { ...cloudParams(openCloud!), method, params }, timeoutMs))?.data, files, startProgress(files), () => {});
    return files.map(file => assets.get(file.uploadId)!);
  },
  wait: ms => new Promise(resolve => setTimeout(resolve, ms)),
  load: () => {
    try {
      const saved: unknown = JSON.parse(localStorage.getItem(key()) ?? "[]");
      return Array.isArray(saved) ? (saved as Row[]).filter(row => typeof row?.messageId === "string" && typeof row.conversation === "string" && !!row.content) : [];
    } catch { return []; }
  },
  save: rows => {
    try { if (rows.length) localStorage.setItem(key(), JSON.stringify(rows)); else localStorage.removeItem(key()); } catch { /* Without storage it lasts as long as the page. */ }
  },
  here: row => row.conversation.startsWith(`${openCloud!.workspaceId}/`),
  back: (row, why) => handBack({ ...row, conversation: chatOf(row.conversation) }, why),
  changed: conversation => {
    if (!conversation.startsWith(`${openCloud!.workspaceId}/`)) return;
    const now = outbox!.view(conversation);
    for (const id of held.keys()) if (!outbox!.sending(id)) { held.delete(id); void deleteAttachments(fileKey(id)); }
    setViews(draft => { draft[chatOf(conversation)] = now; });
  },
};
let outbox: Outbox | null = null;
/** Starts sending what an earlier page left. The composer says first how a refused message gets back to it. */
export function startMessages(back: typeof handBack) {
  handBack = back;
  if (!openCloud || outbox) return;
  for (const row of port.load()) if (row.files.length) held.set(row.messageId, null);
  outbox = new Outbox(port);
  for (const conversation of new Set(port.load().map(row => row.conversation))) port.changed(conversation);
}

export function sendCloudMessage(message: Parameters<Outbox["send"]>[0], files: { id: string; name: string; file: Blob }[]) {
  if (files.length) held.set(message.messageId, files);
  outbox!.send({ ...message, conversation: at(message.conversation) });
}
/** `revision` is the version an edit began from, when that isn't the one on screen now. */
export const act = (chatId: string, messageId: string, verb: Verb, revision?: number) => outbox!.act(at(chatId), messageId, verb, revision);
export const pickSettings = (chatId: string, pick: SettingsPick) => outbox!.pick(at(chatId), pick);
export const refreshConversation = (chatId: string) => outbox!.read(at(chatId));
export async function resumeQueue(chatId: string) {
  await call(M.CLOUD_TASK_COMMAND, { ...cloudParams(openCloud!), request: { commandId: crypto.randomUUID(), sessionId: chatId, action: { type: "pause-queue", paused: false } } });
  void refreshConversation(chatId);
}

const shownIds = (chatId: string) => new Set(state.transcript?.chatId === chatId ? state.transcript.messages.map(entry => entry.id) : []);
const live = (chatId: string) => { const shown = shownIds(chatId); return conversation(chatId).records.filter(record => onItsWay(record) && !shown.has(record.messageId)).sort((a, b) => a.acceptedAt - b.acceptedAt); };
/** Sent and not in the transcript yet: shown at its end, like any message a computer is about to read. */
export function pendingEntries(chatId: string): SessionMessageEntry[] {
  const known = new Set(conversation(chatId).records.map(record => record.messageId));
  return [
    ...live(chatId).map(record => ({ id: record.messageId, text: record.input.text, at: record.acceptedAt })),
    ...conversation(chatId).sending.filter(row => !known.has(row.messageId)).map(row => ({ id: row.messageId, text: row.content.text, at: row.createdAt })),
  ].map(row => ({ id: row.id, role: "user", createdAt: row.at, deviceId: "", parts: [{ kind: "text", id: "t0", text: row.text }] }));
}
/** The messages waiting for their turn or for a person. */
export function queuedMessages(chatId: string): QueuedMessage[] {
  const rows = (state.queue[chatId] ?? []) as QueuedMessage[];
  return queuedRecords(conversation(chatId).records).map(record => {
    const id = record.queueId ?? record.messageId;
    const input = record.input as Content;
    return {
      id, messageId: record.messageId, text: record.input.text, revision: record.revision, heldReason: record.heldReason,
      attachments: [...(input.computerFiles ?? []), ...input.attachments.map(asset => String(asset.originalName ?? ""))],
      deliveryGate: record.heldReason === "being-edited" ? rows.find(row => row.id === id)?.deliveryGate ?? { kind: "editing" } : null,
    };
  });
}

if (openCloud) createRoot(() => {
  createEffect(() => !!cloudController() || state.connection.kind === "connected", online => {
    if (!online) return;
    const go = [...waiting];
    waiting.clear();
    for (const resolve of go) resolve();
  });
  // Read when the chat opens, its turn starts or ends, or its queue changes: that is when the server's word on a
  // message changes.
  createEffect(() => {
    const id = page.selectedChatId;
    if (!id || !outbox || !(cloudController() || state.connection.kind === "connected")) return "";
    const status = state.sessions[id]?.status;
    const queue = ((state.queue[id] ?? []) as QueuedMessage[]).map(row => `${row.id}:${row.revision}:${!!row.deliveryGate}`);
    return [id, state.epoch, status === "working" || status === "awaitingInput", ...queue].join("|");
  }, key => { if (key) void refreshConversation(key.split("|")[0]!); });
  // Nothing announces a message on its way to a computer that isn't connected, so it is read until it arrives.
  createEffect(() => {
    const id = page.selectedChatId;
    return id && live(id).length ? id : null;
  }, id => {
    if (!id) return;
    let timer: ReturnType<typeof setTimeout>;
    let pause = 2_000;
    const next = () => { timer = setTimeout(async () => { if (!document.hidden) await refreshConversation(id); pause = Math.min(pause * 1.5, 15_000); next(); }, pause); };
    next();
    return () => clearTimeout(timer);
  });
});

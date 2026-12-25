// The open cloud workspace's messages, for the composer, its tray and the transcript.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { SessionMessageEntry } from "@/core/protocol";
import type { RpcClient } from "@/core/rpc";
import { state } from "@/core/store";
import { view as page } from "@/core/view";
import { hostedBrowser } from "@/core/auth";
import { cloudController, MESSAGES } from "@/features/connection/cloud";
import { owner, ownerKey, type Owner } from "@/features/plugins-cloud/account";
import { createEffect, createRoot, createStore, untrack } from "solid-js";
import { deleteAttachments, loadAttachments } from "../attachmentStore";
import { cloudParams, openCloud } from "../cloudTarget";
import { digest, startProgress, uploadFiles } from "../cloudUpload";
import type { QueuedMessage } from "../queueEdit";
import { SETTINGS_KEPT, listedRecords, onItsWay, referenceOf, type Content, type MessageRecord, type Reply, type SettingsPick, type Verb } from "./contract";
import { Outbox, OUTBOX, type Port, type Row, type View } from "./outbox";
import { toStop } from "./stop";
import { settled, unrun } from "./unrun";

export type { Row } from "./outbox";

const NOTHING: View = { records: [], sending: [], settings: null, pick: null, paused: false, unavailable: null };
const [views, setViews] = createStore<Record<string, View>>({});
export const conversation = (chatId: string | null | undefined): View => (chatId && views[chatId]) || NOTHING;

/** The references of the messages on screen that failed, wait or are still being sent, for a person to quote. */
const [refs, setRefs] = createStore<Record<string, string>>({});
export const reference = (messageId: string | undefined) => (messageId && refs[messageId] ? ` Reference: ${refs[messageId]}` : "");
/** One line a log reader can find a message by. */
const log = (event: string, messageId: string, more: Record<string, unknown> = {}) => void referenceOf(messageId).then(ref => console.info(JSON.stringify({ event, message_id: messageId, ref, ...more })));

/** Puts a message the cloud didn't take back in the composer. `why` is empty when the person cancelled it. */
let handBack: (row: Row, why: string) => void = () => {};
/** The messages with files of their own: the files while this page lives, null when only the attachment store has them. */
const held = new Map<string, { id: string; name: string; file: Blob }[] | null>();
/** Where a sent message's files wait in the attachment store. */
export const fileKey = (messageId: string) => `outbox:${messageId}`;

const link = (): RpcClient | null => untrack(() => cloudController() ?? (state.connection.kind === "connected" ? rpc : null));
const waiting = new Set<() => void>();
/** A conversation as the outbox names it: any workspace of the account, then the chat. */
const at = (chatId: string) => `${openCloud!.workspaceId}/${chatId}`;
const chatOf = (conversation: string) => conversation.slice(conversation.indexOf("/") + 1);
/** The controller hands the server's answer on as it is: a receipt, a refusal, or an error for anything else. */
const answer = ({ receipt, refusal }: { receipt?: unknown; refusal?: unknown }): Reply => (receipt ? { status: 200, body: receipt } : { status: refusal ? 409 : 0, body: refusal });
const call = <T>(method: string, params: Record<string, unknown>, timeoutMs?: number) => {
  const to = link();
  return to ? to.call<T>(method, params, timeoutMs ? { timeoutMs } : undefined) : Promise.reject(new Error("not connected"));
};

/** The account whose messages this page sends, and the workspace it shows, if any. */
type Who = Owner & { workspaceId: string | null };
let who: Who | null = null;
let outbox: Outbox | null = null;
/**
 * Sends the account's unanswered messages from this page, whichever page it is: a workspace's own, or the home page
 * with none open. Signing out or changing the account ends it; what it saved stays for that account.
 */
function begin(mine: Who | null) {
  who = mine;
  outbox = null;
  if (!mine) return;
  const key = `${OUTBOX}${mine.accountId}:${mine.organizationId ?? ""}`;
  const live = () => who === mine;
  const here = (conversation: string) => mine.workspaceId !== null && conversation.startsWith(`${mine.workspaceId}/`);
  const of = (conversation: string) => { const cut = conversation.indexOf("/"); return { ...cloudParams({ ...mine, workspaceId: conversation.slice(0, cut) }), sessionId: conversation.slice(cut + 1) }; };
  const port: Port = {
    online: () => live() && !!link(),
    whenOnline: () => (live() && link() ? Promise.resolve() : new Promise(resolve => waiting.add(resolve))),
    submit: async (conversation, bytes) => {
      const submit = JSON.parse(bytes) as { messageId: string };
      log("submit_sent", submit.messageId);
      return answer(await call(MESSAGES.submit, { ...of(conversation), submit }));
    },
    act: async (conversation, messageId, bytes) => answer(await call(MESSAGES.act, { ...of(conversation), messageId, act: JSON.parse(bytes) })),
    // Records as they are, or the server's refusal of the read, whose own code is only logged.
    read: async (conversation, since) => (body => {
      if (!body?.refusal) return { status: 200, body };
      console.info(JSON.stringify({ event: "read_refused", session: conversation, code: (body.refusal as { code?: unknown }).code }));
      return answer(body);
    })(await call<{ refusal?: unknown } | null>(MESSAGES.read, { ...of(conversation), ...(since === null ? {} : { since }) })),
    upload: async row => {
      const stored = held.get(row.messageId) ?? (await loadAttachments()).filter(file => file.key === fileKey(row.messageId));
      const files = await Promise.all(row.files.map(async id => {
        const file = stored.find(item => item.id === id);
        if (!file) throw { status: 409, body: { reason: "file-missing", code: "file_not_on_this_device" } } satisfies Reply;
        return { uploadId: id.replace(/-/g, ""), name: file.name, file: file.file, sha256: await digest(file.file) };
      }));
      log("upload_started", row.messageId, { files: files.length });
      try {
        const assets = await uploadFiles(async (method, params, timeoutMs) => (await call<{ data?: unknown } | null>(M.CLOUD_TASK_ASSET, { ...of(row.conversation), method, params }, timeoutMs))?.data, files, startProgress(files), () => {});
        log("upload_finished", row.messageId, { files: files.length });
        return files.map(file => assets.get(file.uploadId)!);
      } catch (error) {
        log("upload_failed", row.messageId, { code: "upload-failed" });
        // The cloud gave this upload's place away: that is final, and the file goes up again as a new one.
        if (String((error as Error)?.message).includes("launch_asset_released")) throw { status: 409, body: { reason: "file-missing", code: "launch_asset_released" } } satisfies Reply;
        throw error;
      }
    },
    wait: ms => new Promise(resolve => setTimeout(resolve, ms)),
    load: () => {
      try {
        const saved: unknown = live() ? JSON.parse(localStorage.getItem(key) ?? "[]") : [];
        return Array.isArray(saved) ? (saved as Row[]).filter(row => typeof row?.messageId === "string" && typeof row.conversation === "string" && !!row.content) : [];
      } catch { return []; }
    },
    save: rows => {
      if (!live()) return;
      try { if (rows.length) localStorage.setItem(key, JSON.stringify(rows)); else localStorage.removeItem(key); } catch { /* Without storage it lasts as long as the page. */ }
    },
    here: row => here(row.conversation),
    back: (row, why) => handBack({ ...row, conversation: chatOf(row.conversation) }, why),
    changed: conversation => {
      if (!live() || !here(conversation)) return;
      const now = outbox!.view(conversation);
      for (const id of held.keys()) if (!outbox!.sending(id)) { held.delete(id); void deleteAttachments(fileKey(id)); }
      setViews(draft => { draft[chatOf(conversation)] = now; });
      for (const id of [...now.sending.map(row => row.messageId), ...now.records.filter(record => record.noticeOpen || record.state === "held" || (record.state !== "started" && !settled(record))).map(record => record.messageId)])
        if (!untrack(() => refs[id])) void referenceOf(id).then(ref => setRefs(draft => { draft[id] = ref; }));
    },
  };
  for (const row of port.load()) if (here(row.conversation)) held.set(row.messageId, null);
  outbox = new Outbox(port);
  for (const conversation of new Set(port.load().map(row => row.conversation))) port.changed(conversation);
}
/** The composer says how a refused message gets back to it; a workspace's page then starts sending what an earlier page left. */
export function startMessages(back: typeof handBack) {
  handBack = back;
  if (!openCloud || outbox) return;
  begin(openCloud);
  // Only now: a reloaded page has its chat open before the outbox is there, and nothing would read it.
  follow();
}

export function sendCloudMessage(message: Parameters<Outbox["send"]>[0], files: { id: string; name: string; file: Blob }[]) {
  if (files.length) held.set(message.messageId, files);
  outbox!.send({ ...message, conversation: at(message.conversation) });
}
/** `revision` is the version an edit began from, when that isn't the one on screen now. */
export const act = (chatId: string, messageId: string, verb: Verb, revision?: number) => outbox!.act(at(chatId), messageId, verb, revision);
/** Removes a message for good: unlike a cancel, its text does not come back to the composer. */
export const remove = (chatId: string, messageId: string) => outbox!.act(at(chatId), messageId, { verb: "cancel" }, undefined, true);
export const pickSettings = (chatId: string, pick: SettingsPick) => outbox!.pick(at(chatId), pick);
export const refreshConversation = (chatId: string) => outbox!.read(at(chatId));
export async function resumeQueue(chatId: string) {
  await call(M.CLOUD_TASK_COMMAND, { ...cloudParams(openCloud!), request: { commandId: crypto.randomUUID(), sessionId: chatId, action: { type: "pause-queue", paused: false } } });
  void refreshConversation(chatId);
}

/** How long a Stop waits for its answer: until then its key takes no second press. */
export const STOP_ANSWER_MS = 20_000;
/** Stops the message whose turn runs, by name, so it can't take the one after it. */
export async function stopTurn(chatId: string) {
  // The records on screen may be from before this turn: a name that is over would stop nothing.
  await Promise.race([refreshConversation(chatId), new Promise(resolve => setTimeout(resolve, 2_000))]);
  const entries = state.transcript?.chatId === chatId ? state.transcript.messages : [];
  const commandId = crypto.randomUUID();
  // A command about no message names itself.
  const messageId = toStop(conversation(chatId).records, entries) ?? commandId;
  await call(M.CLOUD_TASK_COMMAND, { ...cloudParams(openCloud!), request: { commandId, sessionId: chatId, action: { type: "submit", messageId, payload: { kind: "interrupt" } } } }, STOP_ANSWER_MS);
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
/** An Intern's own first message is the brief it got, which nobody wrote. */
const introduces = (id: string) => id.startsWith("intern-introduction-") || id.startsWith("zapper-introduction-");
/** The messages that ended badly and are in no transcript: only their records have what the person wrote. */
export const unrunRecords = (chatId: string) => { const shown = shownIds(chatId); return unrun(conversation(chatId).records.filter(record => !introduces(record.messageId)), shown); };
export const unrunEntries = (chatId: string): SessionMessageEntry[] =>
  unrunRecords(chatId).map(record => ({ id: record.messageId, role: "user", createdAt: record.acceptedAt, deviceId: "", parts: [{ kind: "text", id: "t0", text: record.input.text }] }));
/** The names of a message's files. Their contents may be gone with its Retry, so only the names are shown. */
export const fileNames = (record: MessageRecord) => { const input = record.input as Content; return [...input.attachments.map(asset => String(asset.originalName ?? "")), ...(input.computerFiles ?? []).map(path => path.split("/").pop()!)]; };
/** What is said under a message that ran on the chat's own settings instead of those it named. */
export const settingsKept = (chatId: string, messageId: string) => (conversation(chatId).records.find(record => record.messageId === messageId)?.settingsKept ? SETTINGS_KEPT : null);
/** The messages waiting for their turn or for a person. */
export function queuedMessages(chatId: string): QueuedMessage[] {
  return listedRecords(conversation(chatId).records).map(record => {
    const input = record.input as Content;
    return {
      id: record.queueId ?? record.messageId, messageId: record.messageId, text: record.input.text, revision: record.revision, heldReason: record.heldReason,
      attachments: [...(input.computerFiles ?? []), ...input.attachments.map(asset => String(asset.originalName ?? ""))],
      // An act wins over the edit an older app holds it for, so nothing blocks a row here.
      deliveryGate: null,
    };
  });
}

createRoot(() => {
  createEffect(() => !!cloudController() || state.connection.kind === "connected", online => {
    if (!online) return;
    const go = [...waiting];
    waiting.clear();
    for (const resolve of go) resolve();
  });
  // The hosted home page has no workspace open and still sends: a message never waits for its own page.
  if (!openCloud) createEffect(() => (hostedBrowser() ? ownerKey(owner()) : ""), key => { const mine = key ? untrack(owner) : null; begin(mine && { ...mine, workspaceId: null }); });
});
/** Keeps the open chat's records read. */
const follow = () => createRoot(() => {
  // Read when the chat opens, its turn starts or ends, or its queue changes: that is when the server's word on a
  // message changes.
  createEffect(() => {
    const id = page.selectedChatId;
    if (!id || !(cloudController() || state.connection.kind === "connected")) return "";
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

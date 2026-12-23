// The open cloud chat's messages, for the composer, its tray and the transcript.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { SessionMessageEntry } from "@/core/protocol";
import { RpcError, type RpcClient } from "@/core/rpc";
import { state } from "@/core/store";
import { uuid } from "@/core/util";
import { view as page } from "@/core/view";
import { cloudController, PICK_CONVERSATION_SETTINGS } from "@/features/connection/cloud";
import { createEffect, createRoot, createStore, untrack } from "solid-js";
import { cloudParams, openCloud } from "../cloudTarget";
import { readFailure } from "../cloudSend";
import type { QueuedMessage } from "../queueEdit";
import { Conversation, SendError, type Outgoing, type Port, type View } from "./client";
import { readSettings, type Input, type Intent, type RunSelection, type SettingsPick, type Verb } from "./contract";
import { liveOnServer, pendingMessages, queuedRecords } from "./shown";

export type { Outgoing, View } from "./client";

const NOTHING: View = { recordsKept: false, records: [], outgoing: [], settings: null, pick: null };
const [views, setViews] = createStore<Record<string, View>>({});
export const conversation = (chatId: string | null | undefined): View => (chatId && views[chatId]) || NOTHING;

/** What the composer does with a message or pick the server refused, and what the chat runs with. */
interface Handlers { refused(chatId: string, message: Outgoing, reason: string): void; pickRefused(chatId: string, reason: string): void; selection(chatId: string): RunSelection | null }
let handlers: Handlers = { refused: () => {}, pickRefused: () => {}, selection: () => null };
export const composerHandles = (next: Handlers) => { handlers = next; };

const link = (): RpcClient | null => untrack(() => cloudController() ?? (state.connection.kind === "connected" ? rpc : null));
const waiting = new Set<() => void>();

const outboxKey = (chatId: string) => `zuse.web.outbox.v1:${openCloud!.accountId}:${openCloud!.organizationId ?? ""}:${openCloud!.workspaceId}:${chatId}`;
/** Survives a reload of this tab, no longer: the text is the person's. */
function load(chatId: string): Outgoing[] {
  try {
    const saved: unknown = JSON.parse(sessionStorage.getItem(outboxKey(chatId)) ?? "[]");
    return Array.isArray(saved) ? (saved as Outgoing[]).filter(row => typeof row?.messageId === "string" && !!row.input) : [];
  } catch { return []; }
}
function save(chatId: string, messages: Outgoing[]) {
  try {
    if (messages.length) sessionStorage.setItem(outboxKey(chatId), JSON.stringify(messages));
    else sessionStorage.removeItem(outboxKey(chatId));
  } catch { /* Without storage it lasts as long as the page. */ }
}

const call = async <T>(method: string, params: Record<string, unknown>): Promise<T> => {
  const to = link();
  if (!to) throw new SendError({ kind: "no-answer" });
  try { return await to.call<T>(method, params); } catch (error) {
    throw new SendError(readFailure(error instanceof Error ? error.message : String(error), error instanceof RpcError && error.outcomeUnknown));
  }
};
let picksApart = true;
const port = (chatId: string): Port => ({
  online: () => !!link(),
  whenOnline: () => (link() ? Promise.resolve() : new Promise(resolve => waiting.add(resolve))),
  history: () => call(M.CLOUD_HISTORY, { ...cloudParams(openCloud!), sessionId: chatId }),
  command: async request => (await call<{ data?: unknown }>(M.CLOUD_TASK_COMMAND, { ...cloudParams(openCloud!), queueWhileWaiting: true, request }))?.data,
  pick: async pick => {
    if (!picksApart) return null;
    const { accountId, organizationId, workspaceId } = openCloud!;
    try {
      return readSettings(await call(PICK_CONVERSATION_SETTINGS, { conversation: { chatId, cloud: { accountId, organizationId, workspaceId } }, pick }));
    } catch (error) {
      if (!(error instanceof SendError && error.failure.kind === "refused" && /unknown method|not supported|this controller supports/i.test(error.message))) throw error;
      picksApart = false;
      return null;
    }
  },
  now: () => Date.now(),
  wait: ms => new Promise(resolve => setTimeout(resolve, ms)),
  id: uuid,
  selection: () => handlers.selection(chatId),
  load: () => load(chatId),
  save: messages => save(chatId, messages),
  refused: (message, reason) => handlers.refused(chatId, message, reason),
  pickRefused: reason => handlers.pickRefused(chatId, reason),
  changed: () => setViews(draft => { draft[chatId] = conversations.get(chatId)?.view() ?? NOTHING; }),
});

const conversations = new Map<string, Conversation>();
function of(chatId: string): Conversation {
  let found = conversations.get(chatId);
  if (!found) {
    found = new Conversation(chatId, port(chatId));
    conversations.set(chatId, found);
    const first = found.view();
    if (first.outgoing.length) setViews(draft => { draft[chatId] = first; });
  }
  return found;
}

export const sendCloudMessage = (chatId: string, input: Input, intent: Intent, messageId: string) => of(chatId).send(input, intent, messageId);
export const sendAgain = (chatId: string, messageId: string) => of(chatId).sendAgain(messageId);
export const forget = (chatId: string, messageId: string) => of(chatId).forget(messageId);
export const act = (chatId: string, messageId: string, verb: Verb) => of(chatId).act(messageId, verb);
export const pickSettings = (chatId: string, pick: SettingsPick) => of(chatId).pick(pick);
export const settlePick = (chatId: string) => of(chatId).settlePick();
export async function resumeQueue(chatId: string) {
  await call(M.CLOUD_TASK_COMMAND, { ...cloudParams(openCloud!), request: { commandId: uuid(), sessionId: chatId, action: { type: "pause-queue", paused: false } } });
  void refreshConversation(chatId);
}
export const refreshConversation = (chatId: string) => of(chatId).refresh().catch(() => {});

const shownIds = (chatId: string) => new Set(state.transcript?.chatId === chatId ? state.transcript.messages.map(entry => entry.id) : []);
/** Sent and not in the transcript yet: shown at its end, like any message a computer is about to read. */
export function pendingEntries(chatId: string): SessionMessageEntry[] {
  return pendingMessages(conversation(chatId), shownIds(chatId)).map(row => ({
    id: row.messageId, role: "user", createdAt: row.at, deviceId: "",
    parts: [{ kind: "text", id: "t0", text: row.text }],
  }));
}
/** The messages waiting for their turn; null when the server keeps no records and its queue has to say. */
export function queuedMessages(chatId: string): QueuedMessage[] | null {
  const now = conversation(chatId);
  if (!now.recordsKept) return null;
  const live = (state.queue[chatId] ?? []) as QueuedMessage[];
  return queuedRecords(now).map(record => {
    const id = record.queueId ?? record.messageId;
    return {
      id, messageId: record.messageId, text: record.input.text, revision: record.revision, heldReason: record.heldReason,
      attachments: [...(record.input.computerFiles ?? []), ...record.input.attachments.map(asset => String(asset.originalName ?? ""))],
      deliveryGate: record.heldReason === "being-edited" ? live.find(row => row.id === id)?.deliveryGate ?? { kind: "editing" } : null,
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
    if (!id || !(cloudController() || state.connection.kind === "connected")) return "";
    const status = state.sessions[id]?.status;
    const queue = ((state.queue[id] ?? []) as QueuedMessage[]).map(row => `${row.id}:${row.revision}:${!!row.deliveryGate}`);
    return [id, state.epoch, status === "working" || status === "awaitingInput", ...queue].join("|");
  }, key => { if (key) void refreshConversation(key.split("|")[0]!); });
  // Nothing announces a message on its way to a computer that isn't connected, so it is read until it arrives.
  createEffect(() => {
    const id = page.selectedChatId;
    return id && liveOnServer(conversation(id), shownIds(id)) ? id : null;
  }, id => {
    if (!id) return;
    let timer: ReturnType<typeof setTimeout>;
    let pause = 2_000;
    const next = () => { timer = setTimeout(async () => { if (!document.hidden) await refreshConversation(id); pause = Math.min(pause * 1.5, 15_000); next(); }, pause); };
    next();
    return () => clearTimeout(timer);
  });
});

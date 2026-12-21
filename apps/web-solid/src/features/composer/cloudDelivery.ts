// Sending in an open cloud chat. The server admits each message once under its own identity, so a message whose
// answer was lost is repeated as it was, and one the server lost track of is reviewed before anything new runs.
import { chatRequest } from "@/core/chat";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { state } from "@/core/store";
import { view } from "@/core/view";
import { uuid } from "@/core/util";
import { createEffect, createRoot, createStore } from "solid-js";
import { cloudParams, openCloud } from "./cloudCatalog";
import { queueParams, readSendError, runParams, steerParams, taskCommandRequest, type Identity, type RunSelection, type SendKind } from "./cloudSend";
import { assetRef, readAdmissions, responseStarted, type Lost } from "./deliveryState";

export interface CloudMessage { text: string; prompt: string; attachments: string[]; selection: RunSelection; kind: SendKind }
interface Delivery { unknown: Lost | null; failed: Lost | null; superseded: Lost | null; busy: boolean }
const none: Delivery = { unknown: null, failed: null, superseded: null, busy: false };
const [deliveries, setDeliveries] = createStore<Record<string, Delivery>>({});
export const delivery = (chatId: string): Delivery => deliveries[chatId] ?? none;
const patch = (chatId: string, change: Partial<Delivery>) => setDeliveries(draft => { draft[chatId] = { ...(draft[chatId] ?? none), ...change }; });

// Reviewed or dismissed here; a read from before it can't bring a message back.
const settled = new Set<string>();
/** Messages sent from this page, so Retry repeats their files and settings. */
const sent = new Map<string, CloudMessage>();
function remember(command: string, message: CloudMessage) {
  sent.set(command, message);
  if (sent.size > 16) sent.delete(sent.keys().next().value!);
}

interface Request { method: string; params: Record<string, unknown>; command: string }
/** The last message per chat whose answer never arrived. The same text goes out again as the same request. */
const waiting = new Map<string, { body: string; request: Request }>();

const bodyOf = (message: CloudMessage) => JSON.stringify([message.text, message.attachments]);
/** The held request when this is the message it carries, else a new one. */
function nextRequest(chatId: string, message: CloudMessage): Request {
  const held = waiting.get(chatId);
  const next = held?.body === bodyOf(message) ? held.request : request(chatId, message);
  remember(next.command, message);
  return next;
}
/** Keeps a request whose answer is missing; every other failure means it never arrived. */
function settle(chatId: string, message: CloudMessage, next: Request, error?: unknown) {
  const reason = error === undefined ? null : read(error);
  if (reason?.kind === "unreachable") waiting.set(chatId, { body: bodyOf(message), request: next });
  else waiting.delete(chatId);
  return reason;
}
function request(chatId: string, message: CloudMessage): Request {
  const id: Identity = { chatId, commandId: uuid(), messageId: uuid() };
  if (openCloud) {
    return {
      method: M.CLOUD_TASK_COMMAND,
      command: id.commandId,
      params: {
        ...cloudParams(openCloud),
        request: taskCommandRequest(id, message.kind, message.text, message.prompt, message.selection, message.attachments),
      },
    };
  }
  if (message.kind === "queue") return { method: M.QUEUE_MESSAGE, command: id.commandId, params: queueParams(id, message.text, message.selection, message.attachments) };
  return { method: M.QUEUE_COMMAND, command: id.commandId, params: message.kind === "steer" ? steerParams(id, message.prompt) : runParams(id, message.prompt, message.selection, message.attachments) };
}

const reads = new Map<string, number>();
export async function loadDelivery(chatId: string) {
  if (!openCloud) return;
  const mine = (reads.get(chatId) ?? 0) + 1;
  reads.set(chatId, mine);
  try {
    const reply = await rpc.call<{ commandAdmissions?: unknown }>(M.CLOUD_HISTORY, { ...cloudParams(openCloud), sessionId: chatId });
    if (reads.get(chatId) !== mine || !Array.isArray(reply?.commandAdmissions)) return;
    patch(chatId, readAdmissions(reply.commandAdmissions, settled));
  } catch {
    // The next turn reads it again.
  }
}

async function command(chatId: string, action: Record<string, unknown>) {
  await rpc.call(M.CLOUD_TASK_COMMAND, { ...cloudParams(openCloud!), request: { commandId: uuid(), sessionId: chatId, action } });
}
export const resumeQueue = (chatId: string) => command(chatId, { type: "pause-queue", paused: false });

async function review(chatId: string, item: Lost) {
  await command(chatId, { type: "review-unknown", interruptedCommandId: item.command });
  settled.add(item.command);
}

/** Sends one message. Throws the words to show when it didn't go. */
export async function sendCloudMessage(chatId: string, message: CloudMessage): Promise<void> {
  const next = nextRequest(chatId, message);
  const deliver = async () => {
    // No run starts while an earlier message is in doubt: clear it first, and keep it on screen.
    const lost = delivery(chatId).unknown;
    if (lost && message.kind === "run") {
      await review(chatId, lost);
      patch(chatId, { unknown: null, superseded: lost.text !== null && lost.message && !responseStarted(state.transcript?.messages ?? [], lost.message) ? lost : null });
    }
    await rpc.call(next.method, next.method === M.CLOUD_TASK_COMMAND ? next.params : chatRequest(chatId, next.params));
  };
  try {
    try { await deliver(); } catch (error) {
      if (read(error).kind !== "review") throw error;
      await loadDelivery(chatId);
      await Promise.resolve();
      if (!delivery(chatId).unknown) throw error;
      await deliver();
    }
    settle(chatId, message, next);
  } catch (error) {
    throw new Error(settle(chatId, message, next, error)!.message);
  }
}
const read = (error: unknown) => readSendError(error instanceof Error ? error.message : String(error), error instanceof RpcError && error.outcomeUnknown);

function resend(item: Lost, selection: RunSelection | null): CloudMessage | null {
  const before = sent.get(item.command);
  // A steered or queued message that was lost has no turn to join any more.
  if (before) return { ...before, kind: "run" };
  if (item.text === null || !selection) return null;
  return { text: item.text, prompt: item.text, attachments: item.attachments.flatMap(asset => assetRef(asset) ?? []), selection, kind: "run" };
}

/** Sends a lost or failed message again, as a new one. */
export async function retryLost(chatId: string, which: "unknown" | "failed" | "superseded", selection: RunSelection | null) {
  const item = delivery(chatId)[which];
  if (!item || delivery(chatId).busy) return;
  const message = resend(item, selection);
  if (!message) throw new Error("Choose a model for this chat first.");
  patch(chatId, { busy: true });
  try {
    if (which === "unknown") await review(chatId, item);
    // Reviewed or failed, it holds nothing now; if the new send fails the row stays so Retry still works.
    const next = nextRequest(chatId, message);
    try { await rpc.call(next.method, chatRequest(chatId, next.params)); } catch (error) { settle(chatId, message, next, error); throw error; }
    settle(chatId, message, next);
    settled.add(item.command);
    patch(chatId, { [which]: null });
  } catch (error) {
    if (which === "unknown" && settled.has(item.command)) patch(chatId, { unknown: null, superseded: item });
    throw new Error(read(error).message);
  } finally {
    patch(chatId, { busy: false });
  }
}

/** Drops a lost message. Its text is returned when it never ran, so it can go back in the draft. */
export async function dropLost(chatId: string, which: "unknown" | "failed" | "superseded"): Promise<string | null> {
  const item = delivery(chatId)[which];
  if (!item || delivery(chatId).busy) return null;
  patch(chatId, { busy: true });
  try {
    if (which === "unknown") await review(chatId, item);
    settled.add(item.command);
    patch(chatId, { [which]: null });
  } catch (error) {
    throw new Error(read(error).message);
  } finally {
    patch(chatId, { busy: false });
  }
  const ran = !!item.message && responseStarted(state.transcript?.messages ?? [], item.message);
  return which === "unknown" && item.message && !ran ? item.text : null;
}

if (openCloud) createRoot(() => {
  // A turn's end is when the server knows what became of it.
  createEffect(() => {
    const id = view.selectedChatId;
    const status = id ? state.sessions[id]?.status : undefined;
    return id && state.connection.kind === "connected" ? `${id}|${state.epoch}|${status === "working" || status === "awaitingInput"}` : "";
  }, key => { if (key) void loadDelivery(key.split("|")[0]!); });
});

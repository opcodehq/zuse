// Evidence for the finished turns on screen, asked for in batches and kept for the session: a finished turn never changes.
import { chatRequest } from "@/core/chat";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { createStore, untrack } from "solid-js";
import type { TurnEvidence } from "./evidence-text";

/** The engine's `MAX_EVIDENCE_ENTRIES`. */
const BATCH = 100;
/** Null once the engine has answered that a turn has nothing to show. */
const [found, setFound] = createStore<Record<string, TurnEvidence | null>>({});
const waiting = new Map<string, Set<string>>();
const asked = new Set<string>();

const keyOf = (chatId: string, entryId: string) => `${chatId}/${entryId}`;
export const turnEvidence = (chatId: string, entryId: string): TurnEvidence | null => found[keyOf(chatId, entryId)] ?? null;

/** Ask for a finished turn's evidence with the others drawn in the same frame. */
export function requestEvidence(chatId: string, entryId: string) {
  const key = keyOf(chatId, entryId);
  if (asked.has(key) || untrack(() => key in found)) return;
  asked.add(key);
  if (!waiting.size) setTimeout(flush, 16);
  let entries = waiting.get(chatId);
  if (!entries) waiting.set(chatId, (entries = new Set()));
  entries.add(entryId);
}

function flush() {
  const chats = [...waiting];
  waiting.clear();
  for (const [chatId, entries] of chats) {
    const ids = [...entries];
    for (let at = 0; at < ids.length; at += BATCH) void read(chatId, ids.slice(at, at + BATCH));
  }
}

async function read(chatId: string, entryIds: string[]) {
  try {
    const list = await rpc.call<TurnEvidence[]>(M.GET_TURN_EVIDENCE, chatRequest(chatId, { entryIds }));
    const byId = new Map(list.map((item) => [item.entryId, item]));
    setFound((draft) => { for (const id of entryIds) draft[keyOf(chatId, id)] = byId.get(id) ?? null; });
  } catch {
    // An older engine has no evidence, and a dropped connection asks again after reconnecting.
  } finally {
    for (const id of entryIds) asked.delete(keyOf(chatId, id));
  }
}

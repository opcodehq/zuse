// Evidence for the finished turns on screen, asked for in batches and again when what follows a reply changes.
import { chatRequest } from "@/core/chat";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { createStore } from "solid-js";
import { Asked } from "./evidence-asked";
import type { TurnEvidence } from "./evidence-text";

/** The engine's `MAX_EVIDENCE_ENTRIES`. */
const BATCH = 100;
/** Null once the engine has answered that a turn has nothing to show, or could not answer. */
const [found, setFound] = createStore<Record<string, TurnEvidence | null>>({});
type Question = { entryId: string; followedBy: string };
const waiting = new Map<string, Question[]>();
const asked = new Asked();

const keyOf = (chatId: string, entryId: string) => `${chatId}/${entryId}`;
/** Undefined until the engine has answered. */
export const turnEvidence = (chatId: string, entryId: string): TurnEvidence | null | undefined => found[keyOf(chatId, entryId)];

/** Ask for a finished turn's evidence with the others drawn in the same frame. `followedBy` is the next reply, or whether one is coming. */
export function requestEvidence(chatId: string, entryId: string, followedBy: string) {
  if (!asked.ask(keyOf(chatId, entryId), followedBy)) return;
  if (!waiting.size) setTimeout(flush, 16);
  const questions = waiting.get(chatId) ?? [];
  waiting.set(chatId, [...questions, { entryId, followedBy }]);
}

function flush() {
  const chats = [...waiting];
  waiting.clear();
  for (const [chatId, questions] of chats) {
    for (let at = 0; at < questions.length; at += BATCH) void read(chatId, questions.slice(at, at + BATCH));
  }
}

async function read(chatId: string, questions: Question[]) {
  try {
    const list = await rpc.call<TurnEvidence[]>(M.GET_TURN_EVIDENCE, chatRequest(chatId, { entryIds: questions.map((question) => question.entryId) }));
    const byId = new Map(list.map((item) => [item.entryId, item]));
    setFound((draft) => {
      for (const { entryId, followedBy } of questions) {
        const key = keyOf(chatId, entryId);
        if (asked.current(key, followedBy)) draft[key] = byId.get(entryId) ?? null;
      }
    });
  } catch {
    // An older engine has no evidence, and a dropped connection asks again after reconnecting.
    for (const { entryId, followedBy } of questions) asked.forget(keyOf(chatId, entryId), followedBy);
    setFound((draft) => { for (const { entryId } of questions) draft[keyOf(chatId, entryId)] ??= null; });
  }
}

// Everything the agent did for one message is one turn, though a usage limit, a background task or a restart can split
// it over several entries. It closes once: one footer, with the time of all of them. As desktop's `transcript/turn.rs`.
import type { SessionMessageEntry } from "@/core/protocol";
import { replyText } from "./layout";

export interface Turn {
  workedMs: number;
  entries: SessionMessageEntry[];
}

/** Each turn by the id of the entry that closes it. An entry with nothing to show closes none. */
export function turnsOf(messages: readonly SessionMessageEntry[]): Map<string, Turn> {
  const turns = new Map<string, Turn>();
  let turn: Turn = { workedMs: 0, entries: [] };
  const close = () => {
    const last = turn.entries.at(-1);
    if (last) turns.set(last.id, turn);
    turn = { workedMs: 0, entries: [] };
  };
  for (const entry of messages) {
    if (entry.role === "user") close();
    else if (entry.role === "assistant" && entry.parts.length) {
      turn.entries.push(entry);
      if (entry.status !== "streaming") turn.workedMs += entry.durationMs ?? 0;
    }
  }
  close();
  return turns;
}

/** What copying a turn takes: every reply it shows. */
export const turnText = (turn: Turn) => turn.entries.map(replyText).filter(Boolean).join("\n\n");

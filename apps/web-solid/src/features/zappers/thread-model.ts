// One vocabulary for a Zapper thread on every web surface: its state mark, the colour that mark wears, and the name it goes by.
// A port of crates/protocol/src/presentation/zapper_threads.rs; thread-parity.json pins both to the same answers.
import type { IssueStatus, Zapper } from "@/core/zapper-types";

export type ThreadMark = "working" | "needsYou" | "failed" | "queued" | "done" | "notStarted";
export type ThreadGlyph = "dot" | "clock" | "check" | "ring";
/** A chat's state: a session status, `completed`, or `none` when the thread has no chat yet. */
export type ThreadStatus = "working" | "awaitingInput" | "errored" | "completed" | "idle" | "none";

/** How each mark is drawn. `tone` is the issue status whose colour it wears; none is the quiet grey. */
export const THREAD_LOOKS: Record<ThreadMark, { label: string; glyph: ThreadGlyph; tone: IssueStatus | null }> = {
  working: { label: "Working", glyph: "dot", tone: "inProgress" },
  needsYou: { label: "Needs you", glyph: "dot", tone: "needsYou" },
  failed: { label: "Failed", glyph: "dot", tone: "blocked" },
  queued: { label: "Queued", glyph: "clock", tone: null },
  done: { label: "Done", glyph: "check", tone: "done" },
  notStarted: { label: "Not started", glyph: "ring", tone: null },
};

/** The start queue decides first (a queued thread has no chat); then its chat. A settled chat is done once a turn has run. */
export function threadMark(queued: boolean, status: ThreadStatus, started: boolean): ThreadMark {
  if (queued) return "queued";
  switch (status) {
    case "none": return "notStarted";
    case "working": return "working";
    case "awaitingInput": return "needsYou";
    case "errored": return "failed";
    default: return started ? "done" : "notStarted";
  }
}

const singleLine = (text: string) => text.split(/\s+/).filter(Boolean).join(" ");
const OBJECTIVE_CHARS = 80;
/** A worker's first prompt is this handoff envelope; a chat named from it says nothing, so its name falls through to the objective. */
const ZAPPER_MESSAGE_PREFIX = "[Message from Zapper ";

/** A thread's name: `CODE · issue title` for the issue it works on (the one it owns, else one that lists it), else its conversation's title, else its objective. */
export function threadLabel(zapper: Pick<Zapper, "workers" | "issues">, chatId: string, title?: string | null): string {
  const issue = zapper.issues.find(i => i.details.owner?.type === "thread" && i.details.owner.chatId === chatId)
    ?? zapper.issues.find(i => i.threads.includes(chatId));
  if (issue) {
    const name = singleLine(issue.details.title);
    return name ? `ZAP-${issue.number} · ${name}` : `ZAP-${issue.number}`;
  }
  const chatTitle = singleLine(title ?? "");
  if (chatTitle && !chatTitle.startsWith(ZAPPER_MESSAGE_PREFIX)) return chatTitle;
  const objective = singleLine(zapper.workers.find(w => w.chatId === chatId)?.objective ?? "");
  return objective ? Array.from(objective).slice(0, OBJECTIVE_CHARS).join("") : "Earlier thread";
}

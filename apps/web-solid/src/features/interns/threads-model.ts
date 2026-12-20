import { state } from "@/core/store";
import type { InternWorker, Intern } from "@/core/intern-types";
export function workerStatus(worker: InternWorker) {
  if (worker.queuePosition !== undefined) return `Queued · ${worker.queuePosition}`;
  const status=state.sessions[worker.chatId]?.status;
  return status === "working" ? "Working" : status === "awaitingInput" ? "Waiting for input" : status === "errored" ? "Needs attention" : state.chats[worker.chatId]?.lastMessageAt || state.sessions[worker.chatId]?.startedAt ? "Idle" : "Starting";
}
export function workerRank(worker: InternWorker) {
  const status=state.sessions[worker.chatId]?.status;
  if(worker.queuePosition !== undefined) return 2;
  return status === "working" ? 0 : ["awaitingInput","errored"].includes(status ?? "") ? 1 : 3;
}
export function finishedThreads(intern: Intern) {
  return [...new Set([...intern.issues].reverse().flatMap(issue=>[...issue.threads].reverse()))].filter(id=> /^(intern|zot)-worker-/.test(id) && !intern.workers.some(worker=>worker.chatId===id) && !state.chats[id]?.archived);
}

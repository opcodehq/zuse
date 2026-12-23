// Run groups (crates/protocol/src/run_groups.rs): one prompt sent to several models. Pure helpers, no store.
import type { Chat } from "@/core/protocol";

export const MAX_CANDIDATES = 5;

export type RunGroupStatus = "running" | "needsInput" | "finished" | "failed" | "stopped";

export interface RunGroupMember {
  chatId: string;
  config: NonNullable<Chat["config"]>;
  status: RunGroupStatus;
  error?: string | null;
  message?: string | null;
  durationMs?: number | null;
  costUsd?: number | null;
  changes?: { files: number; additions: number; deletions: number } | null;
}

export interface RunGroup {
  id: string;
  spaceId: string;
  prompt: string;
  /** The commit every candidate's worktree starts from. */
  base: string;
  state: "open" | "kept" | "closed";
  winner?: string | null;
  lead: string;
  members: RunGroupMember[];
  createdAt: string;
}

export const openGroupOf = (groups: RunGroup[], chatId: string | null | undefined) =>
  chatId ? groups.find(group => group.state === "open" && group.members.some(member => member.chatId === chatId)) : undefined;

/** The candidate a chat was or is, whatever became of its group. */
export const memberOf = (groups: RunGroup[], chatId: string) => groups.flatMap(group => group.members).find(member => member.chatId === chatId);

/** One pick for a new chat. The same model on two accounts is two picks. */
export interface Pick { harness: string; model: string; accountId?: string }
export const samePick = (a: Pick, b: Pick) => a.harness === b.harness && a.model === b.model && a.accountId === b.accountId;

/** Add or remove a pick. The last one stays, and a full list takes no more. */
export function togglePick(picks: Pick[], pick: Pick): Pick[] {
  const rest = picks.filter(other => !samePick(other, pick));
  if (rest.length < picks.length) return rest.length ? rest : picks;
  return picks.length < MAX_CANDIDATES ? [...picks, pick] : picks;
}

export const STATUS_LABELS: Record<RunGroupStatus, string> = {
  running: "Working", needsInput: "Needs input", finished: "Done", failed: "Failed", stopped: "Stopped",
};

export const stillWorking = (members: RunGroupMember[]) => members.filter(member => member.status === "running" || member.status === "needsInput").length;

/** What choosing does to the agents that have not finished; null when nothing is running. */
export function stopWarning(group: RunGroup, winner: string | null): string | null {
  const working = stillWorking(group.members.filter(member => member.chatId !== winner));
  if (!working) return null;
  return working === 1
    ? "1 model is still working. Its chat will be stopped and archived."
    : `${working} models are still working. Their chats will be stopped and archived.`;
}

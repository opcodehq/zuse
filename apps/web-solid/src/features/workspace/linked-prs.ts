import { summaryKey } from "./pr-summary-refresh";
import type { ChangeRequestSummary, OwnedPullRequest } from "./types";

export interface LinkedPrRow {
  url: string;
  number: number;
  title: string;
  state: string;
  isDraft: boolean;
}

/** Ownership is scoped to the chat locally and to its workspace in the cloud. */
export function linkedPrRows(owned: readonly OwnedPullRequest[], branch: ChangeRequestSummary | null | undefined, chatId: string, workspaceId?: string | null): LinkedPrRow[] {
  const rows = new Map<string, LinkedPrRow>();
  for (const pr of owned) {
    if (workspaceId ? pr.workspaceId !== workspaceId : pr.workspaceId || pr.chatKey !== `chat:${chatId}`) continue;
    rows.set(pr.url, { url: pr.url, number: pr.number, title: pr.title, state: pr.state, isDraft: !!pr.draft });
  }
  if (branch && !rows.has(branch.url)) rows.set(branch.url, { ...branch, isDraft: !!branch.isDraft });
  return [...rows.values()];
}

/** Wait for every linked PR to load so a partial total never looks like the full change. */
export function sumPrCounts(rows: readonly { url: string; targetDeviceId?: string | null }[], metadata: Readonly<Record<string, { additions: number; deletions: number } | null>>) {
  if (!rows.length) return null;
  let additions = 0, deletions = 0;
  for (const row of rows) {
    const detail = metadata[summaryKey(row.url, row.targetDeviceId)];
    if (!detail) return null;
    additions += detail.additions;
    deletions += detail.deletions;
  }
  return { additions, deletions };
}

// The board's groups, order and row wording (crates/ui/src/pull_requests.rs, change_request_assessment.rs).
import type { ChangeRequestListItem } from "@/features/workspace/types";

export type Group = "Needs attention" | "Awaiting review" | "Approved" | "Drafts" | "Merged" | "Closed";
const GROUPS: Group[] = ["Needs attention", "Awaiting review", "Approved", "Drafts", "Merged", "Closed"];
export type Sort = "updated" | "opened" | "changes";

const token = (value: string | null | undefined) => (value ?? "").replace(/_/g, "").toLowerCase();

/** What stands between an open pull request and merging, or asks something of the reader. */
export function reasons(item: ChangeRequestListItem): string[] {
  if (item.state.toLowerCase() !== "open") return [];
  return [
    item.ci?.state === "failed" && "CI failing",
    token(item.reviewDecision) === "changesrequested" && "Changes requested",
    token(item.mergeability) === "conflicting" && "Merge conflicts",
    item.viewerReviewRequested && !item.isDraft && "Review requested",
  ].filter((reason): reason is string => !!reason);
}

export function groupOf(item: ChangeRequestListItem): Group {
  const state = item.state.toLowerCase();
  if (state === "merged") return "Merged";
  if (state === "closed") return "Closed";
  if (item.isDraft) return "Drafts";
  if (reasons(item).length) return "Needs attention";
  return token(item.reviewDecision) === "approved" ? "Approved" : "Awaiting review";
}

/** The row's status words; CI has its own label. */
export function statusText(item: ChangeRequestListItem): string {
  const state = item.state.toLowerCase();
  if (state === "merged") return "Merged";
  if (state === "closed") return "Closed";
  return [item.isDraft && "Draft", ...reasons(item).filter(reason => reason !== "CI failing"), token(item.reviewDecision) === "approved" && "Approved"]
    .filter(Boolean).join(" · ");
}

export function matches(item: ChangeRequestListItem, query: string): boolean {
  const text = `${item.title} #${item.number} ${item.author.login}`.toLowerCase();
  return query.toLowerCase().split(/\s+/).every(term => text.includes(term));
}

export function board(items: ChangeRequestListItem[], query: string, sort: Sort): { group: Group; items: ChangeRequestListItem[] }[] {
  const at = (value?: string) => Date.parse(value ?? "") || 0;
  const rank = (item: ChangeRequestListItem) =>
    sort === "changes" ? item.additions + item.deletions : at(sort === "opened" ? item.createdAt ?? item.updatedAt : item.updatedAt);
  const shown = items.filter(item => matches(item, query)).sort((a, b) => rank(b) - rank(a) || at(b.updatedAt) - at(a.updatedAt));
  return GROUPS.map(group => ({ group, items: shown.filter(item => groupOf(item) === group) })).filter(entry => entry.items.length);
}

// What the Intern Overview lists in each section. A port of the Overview split in crates/viewport/src/intern_issues.rs.
import type { IssuePriority, IssueStatus, InternDecision, InternIssue } from "@/core/intern-types";
import { ISSUE_STATUS_ORDER } from "@/ui/issue-status";
import type { ThreadMark } from "./thread-model";

const PRIORITIES: IssuePriority[] = ["urgent", "high", "normal", "low"];
const CLOSED = new Set(["done", "canceled"]);

/** Open issues in board order, then by priority. What needs you has its own tile, so it is left out. */
export function overviewIssues(issues: readonly InternIssue[]): InternIssue[] {
  return issues
    .filter(issue => !CLOSED.has(issue.details.status) && issue.details.status !== "needsYou")
    .sort((a, b) =>
      ISSUE_STATUS_ORDER.indexOf(a.details.status) - ISSUE_STATUS_ORDER.indexOf(b.details.status)
      || PRIORITIES.indexOf(a.details.priority) - PRIORITIES.indexOf(b.details.priority));
}

const LIVE: ReadonlySet<ThreadMark> = new Set(["working", "needsYou", "queued", "failed"]);
/** The Overview's Threads section lists only live threads; finished and not-started ones stay in the Threads tab. */
export const overviewThreadShown = (mark: ThreadMark) => LIVE.has(mark);

/** Folded groups, by name. Returns the next set: toggling one leaves the others alone. */
export function toggleSection(folded: readonly string[], title: string): string[] {
  return folded.includes(title) ? folded.filter(t => t !== title) : [...folded, title];
}

/** How much of the work is done. Canceled work doesn't count; `live` is what is under way. */
export function progressOf(issues: readonly InternIssue[]): { done: number; live: number; total: number } {
  const count = (...statuses: IssueStatus[]) => issues.filter(i => statuses.includes(i.details.status)).length;
  return { done: count("done"), live: count("inProgress", "inReview"), total: issues.length - count("canceled") };
}

export type Segment = "done" | "live" | "rest";
/** The progress bar's blocks: one per task, or scaled to `max` blocks when there are more. A started share never rounds away, and only finished work fills the bar. */
export function segments({ done, live, total }: { done: number; live: number; total: number }, max = 12): Segment[] {
  const size = Math.min(total, max);
  const share = (n: number) => (total <= max ? n : n === 0 ? 0 : Math.min(n === total ? size : size - 1, Math.max(1, Math.round((n * size) / total))));
  const filled = share(done);
  const active = Math.min(share(live), size - filled);
  return Array.from({ length: size }, (_, i) => (i < filled ? "done" : i < filled + active ? "live" : "rest"));
}

/** "now", "5m", "3h", "2d", "1w": a row's age column. */
export function shortAge(millis: number, now = Date.now()): string {
  const s = Math.max(0, Math.floor((now - millis) / 1000));
  return s < 60 ? "now" : s < 3600 ? `${Math.floor(s / 60)}m` : s < 86400 ? `${Math.floor(s / 3600)}h` : s < 604800 ? `${Math.floor(s / 86400)}d` : `${Math.floor(s / 604800)}w`;
}

/** Whether an issue answers a search: its number, title, description or labels. */
export const issueMatches = (issue: InternIssue, query: string) =>
  `zap-${issue.number} ${issue.details.title} ${issue.details.description} ${issue.details.labels.join(" ")}`.toLowerCase().includes(query.trim().toLowerCase());

export interface WorkGroup { status: IssueStatus; issues: InternIssue[]; decisions: InternDecision[] }
/** The Work tab's groups in board order, with unanswered decisions under Needs you. `whole` keeps Done and Canceled listed while they are empty. */
export function workGroups(issues: readonly InternIssue[], decisions: readonly InternDecision[], whole: boolean): WorkGroup[] {
  return ISSUE_STATUS_ORDER
    .map(status => ({
      status,
      issues: issues.filter(issue => issue.details.status === status).sort((a, b) => PRIORITIES.indexOf(a.details.priority) - PRIORITIES.indexOf(b.details.priority)),
      decisions: status === "needsYou" ? decisions.filter(d => d.answer === null) : [],
    }))
    .filter(group => group.issues.length || group.decisions.length || (whole && CLOSED.has(group.status)));
}

/** "#12" for a pull request's address. */
export const prNumber = (url: string) => `#${url.replace(/\/$/, "").split("/").at(-1)}`;

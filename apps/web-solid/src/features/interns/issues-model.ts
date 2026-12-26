// What the Intern Overview lists in each section. A port of the Overview split in crates/viewport/src/intern_issues.rs.
import type { IssuePriority, IssueStatus, Intern, InternDecision, InternFile, InternIssue } from "@/core/intern-types";
import { ISSUE_STATUS_ORDER } from "@/ui/issue-status";
import type { ThreadMark } from "./thread-model";
import { latestFiles } from "./files-model";

const PRIORITIES: IssuePriority[] = ["urgent", "high", "normal", "low"];
const CLOSED = new Set(["done", "canceled"]);

/** Open issues in board order, then by priority. Needs-you issues have their own section, so they are left out. */
export function overviewIssues(issues: readonly InternIssue[]): InternIssue[] {
  return issues
    .filter(issue => !CLOSED.has(issue.details.status) && issue.details.status !== "needsYou")
    .sort((a, b) =>
      ISSUE_STATUS_ORDER.indexOf(a.details.status) - ISSUE_STATUS_ORDER.indexOf(b.details.status)
      || PRIORITIES.indexOf(a.details.priority) - PRIORITIES.indexOf(b.details.priority));
}

export type NeedsYouRow = { kind: "issue"; issue: InternIssue } | { kind: "decision"; decision: InternDecision };

/** What waits on the user: every Needs you issue, most urgent first, then each decision with no answer. Empty hides the section. */
export function overviewNeedsYou(intern: Pick<Intern, "issues" | "decisions">): NeedsYouRow[] {
  const issues = intern.issues
    .filter(issue => issue.details.status === "needsYou")
    .sort((a, b) => PRIORITIES.indexOf(a.details.priority) - PRIORITIES.indexOf(b.details.priority))
    .map(issue => ({ kind: "issue", issue }) as const);
  const decisions = intern.decisions.filter(d => d.answer === null).map(decision => ({ kind: "decision", decision }) as const);
  return [...issues, ...decisions];
}

const LIVE: ReadonlySet<ThreadMark> = new Set(["working", "needsYou", "queued", "failed"]);
/** The Overview's Threads section lists only live threads; finished and not-started ones stay in the Threads tab. */
export const overviewThreadShown = (mark: ThreadMark) => LIVE.has(mark);

/** Drive files worth showing on the Overview: the latest non-empty version, skipping the untouched starter instructions. */
export function overviewFiles(files: readonly InternFile[]): InternFile[] {
  return latestFiles(files).filter(f => f.content.trim() && (f.path !== "INSTRUCTIONS.md" || f.version > 1));
}

/** Folded Overview sections, by title. Returns the next set: toggling one leaves the others alone. */
export function toggleSection(folded: readonly string[], title: string): string[] {
  return folded.includes(title) ? folded.filter(t => t !== title) : [...folded, title];
}

/** "now", "5m", "3h", "2d", "1w": a row's age column. */
export function shortAge(millis: number, now = Date.now()): string {
  const s = Math.max(0, Math.floor((now - millis) / 1000));
  return s < 60 ? "now" : s < 3600 ? `${Math.floor(s / 60)}m` : s < 86400 ? `${Math.floor(s / 3600)}h` : s < 604800 ? `${Math.floor(s / 86400)}d` : `${Math.floor(s / 604800)}w`;
}

/** Whether an issue answers a search: its number, title, description or labels. */
export const issueMatches = (issue: InternIssue, query: string) =>
  `zap-${issue.number} ${issue.details.title} ${issue.details.description} ${issue.details.labels.join(" ")}`.toLowerCase().includes(query.trim().toLowerCase());

export interface WorkGroup { status: IssueStatus; issues: InternIssue[] }
/** The Work tab's groups in board order. `whole` keeps Done and Canceled listed while they are empty. */
export function workGroups(issues: readonly InternIssue[], whole: boolean): WorkGroup[] {
  return ISSUE_STATUS_ORDER
    .map(status => ({
      status,
      issues: issues.filter(issue => issue.details.status === status).sort((a, b) => PRIORITIES.indexOf(a.details.priority) - PRIORITIES.indexOf(b.details.priority)),
    }))
    .filter(group => group.issues.length || (whole && CLOSED.has(group.status)));
}

/** "#12" for a pull request's address. */
export const prNumber = (url: string) => `#${url.replace(/\/$/, "").split("/").at(-1)}`;

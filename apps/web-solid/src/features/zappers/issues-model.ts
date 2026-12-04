// What the Zapper Overview lists as open issues. Needs you is a status like the others: those issues are ordinary rows, listed first and counted.
import type { IssuePriority, ZapperIssue } from "@/core/zapper-types";
import { ISSUE_STATUS_ORDER } from "@/ui/issue-status";

const PRIORITIES: IssuePriority[] = ["urgent", "high", "normal", "low"];
const CLOSED = new Set(["done", "canceled"]);

/** Open issues in board order (Needs you first), then by priority. */
export function overviewIssues(issues: readonly ZapperIssue[]): ZapperIssue[] {
  return issues
    .filter(issue => !CLOSED.has(issue.details.status))
    .sort((a, b) =>
      ISSUE_STATUS_ORDER.indexOf(a.details.status) - ISSUE_STATUS_ORDER.indexOf(b.details.status)
      || PRIORITIES.indexOf(a.details.priority) - PRIORITIES.indexOf(b.details.priority));
}

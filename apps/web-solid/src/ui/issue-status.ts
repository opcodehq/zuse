// Issue status order and labels, kept free of components so plain modules and tests can use them.
import type { IssueStatus } from "@/core/zapper-types";

export const ISSUE_STATUS_ORDER: IssueStatus[] = ["needsYou", "inReview", "inProgress", "blocked", "todo", "backlog", "done", "canceled"];

export const ISSUE_STATUS_LABELS: Record<IssueStatus, string> = {
  needsYou: "Needs you",
  inReview: "In review",
  inProgress: "In progress",
  blocked: "Blocked",
  todo: "Todo",
  backlog: "Backlog",
  done: "Done",
  canceled: "Canceled",
};

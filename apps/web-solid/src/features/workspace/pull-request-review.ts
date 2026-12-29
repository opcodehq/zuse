// A pull request review as the engine keeps it, and what the page says about it. The engine owns the
// comments and posts them; mirrors crates/protocol/src/pull_request_review.rs.
import type { Side } from "./placement";

export const CAPABILITY = "pull-request-review-v1";

export type Verdict = "comment" | "approve" | "requestChanges";
export type Block = "ownPullRequest" | "locked" | "archived" | "readOnlySignIn" | "unknown";

/** Lines of the changes; `line` is the last one, where the comment is shown. */
export interface DraftLines {
  path: string;
  side: Side;
  startLine: number;
  line: number;
  /** The commented code, to recognize it by when it no longer fits. */
  code?: string;
  /** The commits whose changes the lines are of. */
  headRefOid?: string;
  baseRefOid?: string;
}
export type DraftPlace = ({ kind: "lines" } & DraftLines) | { kind: "reply"; threadId: string };

/** A comment only the engine has. Misplaced: the lines or the thread it was written for are gone. */
export interface ReviewDraft {
  id: string;
  body: string;
  place: DraftPlace;
  misplaced?: boolean;
}

export interface ReviewProblem {
  kind: string;
  /** GitHub's own words, when it gave a reason. */
  detail?: string;
}

export interface SentReview {
  verdict?: Verdict;
  comments: number;
  url: string;
  at: number;
}

export interface PullRequestReview {
  url: string;
  /** Grows whenever the comments or the summary change. */
  revision: number;
  /** Absent until GitHub has said what the signed-in account may do. */
  access?: { login: string; blocked?: Block; verdictBlocked?: Block };
  summary: string;
  drafts: ReviewDraft[];
  /** Comments of an unsent review this account began on GitHub. */
  startedOnGithub?: number;
  files?: Record<string, "viewed" | "changed">;
  sending?: { verdict?: Verdict; drafts: string[] };
  problem?: ReviewProblem;
  sent?: SentReview;
}

/** The answer to every change; the review itself arrives through the watch. */
export interface ReviewReply {
  revision: number;
  problem?: ReviewProblem;
}

export type ReviewEdit =
  | { kind: "comment"; id: string; body: string; path: string; side: Side; startLine: number; line: number; headRefOid: string; baseRefOid: string; misplaced?: boolean }
  | { kind: "reply"; id: string; threadId: string; body: string }
  | { kind: "text"; id: string; body: string }
  | { kind: "remove"; id: string }
  | { kind: "moveToSummary"; id: string }
  | { kind: "summary"; body: string };

export const VERDICTS: { value: Verdict; label: string; icon: string }[] = [
  { value: "comment", label: "Comment", icon: "chat-round-line" },
  { value: "approve", label: "Approve", icon: "check-circle" },
  { value: "requestChanges", label: "Request changes", icon: "pen-new-square" },
];

/** What the summary asks for. */
export const SUMMARY_HINTS: Record<Verdict, string> = {
  comment: "What do you think of it?",
  approve: "Say what you liked (optional)",
  requestChanges: "What has to change first?",
};

const BLOCKS: Record<Block, string> = {
  ownPullRequest: "GitHub doesn’t let you approve or request changes on your own pull request.",
  locked: "This conversation is locked. Only people who can write to the repository can comment.",
  archived: "This repository is archived, so nobody can comment.",
  readOnlySignIn: "This GitHub sign-in can only read this repository. Sign in with one that can comment.",
  unknown: "GitHub doesn’t let this account do that here.",
};
export const blockText = (block: Block) => BLOCKS[block] ?? BLOCKS.unknown;

const PROBLEMS: Record<string, string> = {
  rateLimited: "GitHub’s request limit is reached. Nothing changed on GitHub. Try again later.",
  offline: "GitHub couldn’t be reached. Nothing changed there.",
  signedOut: "GitHub needs you to sign in again. Nothing changed there.",
  notAllowed: "GitHub doesn’t let this account do that. Nothing changed there.",
  newCommits: "This pull request has new commits. Nothing was posted. Look at them, then send again.",
  changed: "This review was changed in another window. Nothing was posted. Look it over, then send again.",
  misplaced: "A comment no longer fits the changes. Nothing was posted. Open your review to see which.",
  startedOnGithub: "You already started a review on GitHub. Nothing was posted. Open your review to continue it here.",
  interrupted: "The connection to GitHub broke. Nothing was posted, and your drafts are still here.",
  unconfirmed: "The connection to GitHub broke at the last step. Zuse is checking whether this arrived, and won’t post it twice.",
};
export function problemText(problem: ReviewProblem): string {
  const text = PROBLEMS[problem.kind];
  if (text) return text;
  return problem.detail ? `GitHub refused this: ${problem.detail}` : "GitHub refused this. Nothing changed there.";
}

export const DISCONNECTED = "Zuse can’t reach the computer that keeps this review. What you typed isn’t saved yet.";
export const DISCONNECTED_SENDING = "Zuse lost the computer that posts this. It will show here whether it was posted once it’s back.";

export const sentText = (verdict: Verdict) => ({ approve: "You approved these changes", requestChanges: "You requested changes", comment: "Review sent" })[verdict];

/** The same in the few words that fit on a button. */
export const doneText = (verdict: Verdict) => ({ approve: "Approved", requestChanges: "Changes requested", comment: "Reviewed" })[verdict];

/** "src/app.ts:12-14", or that it was a reply. */
export function placeText(place: DraftPlace): string {
  if (place.kind === "reply") return "Reply";
  return `${place.path}:${place.startLine < place.line ? `${place.startLine}-${place.line}` : place.line}`;
}

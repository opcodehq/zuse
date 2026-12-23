// The review loop as the engine reports it (crates/protocol/src/review_loop.rs).
export const MAX_ROUNDS = 5;

export interface Reviewer { harness: string; model?: string | null; reasoning?: string | null }
export interface ReviewLoopSettings { enabled: boolean; reviewer?: Reviewer; maxRounds: number }
export interface ReviewLoopStatus extends ReviewLoopSettings {
  chatId: string;
  phase: "idle" | "reviewing" | "fixing";
  round: number;
  /** Who reviews when no reviewer is chosen. */
  automaticReviewer?: Reviewer;
  reviewerChatId?: string;
  unavailable?: string;
}
export interface ReviewRound {
  round: number;
  maxRounds: number;
  reviewer: Reviewer;
  reviewerChatId: string;
  state: "reviewing" | "found" | "findings" | "clean" | "capReached" | "stopped" | "interrupted" | "failed";
  findings?: number;
  notes?: number;
  detail?: string;
}

export const OFF: ReviewLoopSettings = { enabled: false, maxRounds: 2 };

const count = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

/** The row's text after the reviewer's name: `ReviewRound::summary`. */
export function roundSummary(round: ReviewRound): string {
  const findings = count(round.findings ?? 0, "finding");
  const notes = round.notes ? `, ${count(round.notes, "note")}` : "";
  const detail = round.detail ? `: ${round.detail}` : "";
  // Findings nobody has handled when the loop ends.
  const left = round.findings ? `, ${findings} left${notes}` : "";
  switch (round.state) {
    case "reviewing": return "Reviewing the change…";
    case "found": return `${findings} waiting to be sent${notes}`;
    case "findings": return `${findings} sent to the agent${notes}`;
    case "clean": return `Clean${notes}`;
    case "capReached": return `Stopped after ${count(round.round, "round")}${detail}${left}`;
    case "stopped": return `Stopped${detail}${left}`;
    case "interrupted": return `Stopped by your message${left}`;
    case "failed": return `Review failed${detail}`;
    // A state from a newer engine.
    default: return "";
  }
}

/** What the composer's chip says while the loop is on. */
export function chipLabel(status: Pick<ReviewLoopStatus, "phase" | "round" | "maxRounds">): string {
  if (status.phase === "idle") return "Review";
  return `${status.phase === "fixing" ? "Fixing" : "Reviewing"} ${Math.max(1, status.round)} of ${status.maxRounds}`;
}

/** Whether an agent can read without changing files: `can_review`. */
export const canReview = (harness: string) => harness !== "pi" && harness !== "muse" && harness !== "mock";

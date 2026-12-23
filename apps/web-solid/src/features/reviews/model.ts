// Review runs as the engine reports them. Findings live on GitHub as a pull request review;
// Zuse only shows the run's state, its live progress and a link to what it posted.
export type Stage = "queued" | "fetching" | "reviewing" | "verifying" | "posting" | "complete" | "incomplete" | "failed" | "cancelled";
export type Backend = "codex" | "claude";
export interface Request {
  requestId: string;
  url: string;
  backend: Backend;
  accountId: string | null;
  model: string | null;
}
export interface Run {
  id: string;
  request: Request;
  stage: Stage;
  createdAt: number;
  updatedAt: number;
  head: string | null;
  summary: string | null;
  findings: number;
  unresolved?: number;
  error: string | null;
  activity?: string[];
  reviewUrl?: string | null;
  /** Started by the engine for a new pull request or a push. */
  automatic?: boolean;
}
/** GetAutoReview (protocol `AutoReviewStatus`): what automatic review is doing for one pull request. */
export interface AutoReview {
  autoReview: boolean;
  fixReviewFindings: boolean;
  phase: "idle" | "waiting" | "skipped" | "fixing" | "notFixed" | "stopped" | "resolved";
  /** One sentence for a wait or a refusal. */
  reason?: string | null;
  round: number;
  maxRounds: number;
}
export interface Choice {
  backend: Backend;
  accountId: string | null;
}

export const active = (stage: Stage) => ["queued", "fetching", "reviewing", "verifying", "posting"].includes(stage);

export const samePr = (a: string, b: string) => a.replace(/\/$/, "").toLowerCase() === b.replace(/\/$/, "").toLowerCase();

const issues = (n: number) => `${n} issue${n === 1 ? "" : "s"} found`;

const rounds = (n: number) => `${n} round${n === 1 ? "" : "s"}`;

/** Whether the pull request has moved on from the commit `run` read. */
export const outdated = (run: Run | undefined, head?: string) => !!head && !!run?.head && run.head !== head;

/** One line under the section title: what happened last, in plain words. */
export function statusLine(run: Run | undefined, head?: string, auto?: AutoReview | null): string {
  if (!run) return "Not reviewed yet";
  switch (run.stage) {
    case "queued":
      return "Waiting for another review to finish";
    case "fetching":
      return "Getting the latest changes";
    case "reviewing":
      return "Reviewing the latest changes";
    case "verifying":
      return "Double-checking what it found";
    case "posting":
      return "Posting the review to GitHub";
    case "cancelled":
      return "Review cancelled";
    case "failed":
      return "Review failed";
    case "incomplete":
      return "The last review didn't finish";
    case "complete":
      if (outdated(run, head)) return "New commits since the last review";
      if (auto?.phase === "resolved" && !run.findings) return `All findings fixed in ${rounds(auto.round)}`;
      const found = run.unresolved ? `${run.findings} inline · ${run.unresolved} unverified` : run.findings ? issues(run.findings) : "No inline findings";
      return run.reviewUrl ? `${found} · posted to GitHub` : found;
  }
}

/** What automatic review adds to the status line, after a dot; null when it has nothing to add. */
export function autoLine(auto: AutoReview | null, run: Run | undefined, head?: string): string | null {
  if (run && active(run.stage)) return run.automatic ? "started automatically" : null;
  // How the last findings ended says nothing about newer commits.
  if (auto?.phase !== "fixing" && outdated(run, head)) return null;
  switch (auto?.phase) {
    case "fixing":
      return `fixing, round ${auto.round} of ${auto.maxRounds}`;
    case "notFixed":
      return "the chat pushed no fix";
    case "stopped":
      return `stopped after ${rounds(auto.round)} of fixes`;
    case "resolved":
      // With nothing found, the status line itself says so.
      return run?.findings ? `fixed in ${rounds(auto.round)}` : null;
    default:
      return null;
  }
}

export const backendName = (backend: Backend) => (backend === "codex" ? "Codex" : "Claude");

// GetCodeReview, as the engine decides it (protocol `ReviewDetail` / `ReviewFinding` in
// crates/protocol/src/code_review.rs). Clients render these; they never read the raw report.
export type Severity = "critical" | "high" | "medium" | "low";
/** `old` is the PR's base (the diff's left side), `new` its head (the right side). */
export type Side = "old" | "new";
export interface Finding {
  id: string;
  title: string;
  severity: Severity;
  path: string;
  side: Side;
  startLine: number;
  endLine: number;
  /** Posted to GitHub as an inline comment; only these have a thread to resolve. */
  posted: boolean;
}
export interface Detail {
  run: Run;
  headline: string;
  /** Worst first. */
  findings: Finding[];
}
/** A GitHub review thread; the engine names the finding it was posted for. */
export interface ReviewThread {
  isResolved: boolean;
  zuseFinding?: string | null;
}

export const severityLabel = (s: Severity) => s.charAt(0).toUpperCase() + s.slice(1);

/** Where a finding points, shown under its title: "retry.ts · Lines 2-3". */
export function findingLocation(f: Finding): string {
  const name = f.path.slice(f.path.lastIndexOf("/") + 1);
  const lines = f.startLine === f.endLine ? `${name} · Line ${f.startLine}` : `${name} · Lines ${f.startLine}-${f.endLine}`;
  return f.posted ? lines : `${lines} · not posted`;
}

/** IDs of findings whose GitHub thread is resolved. */
export const resolvedFindings = (threads: ReviewThread[] | null | undefined) => new Set((threads ?? []).flatMap((t) => (t.isResolved && t.zuseFinding ? [t.zuseFinding] : [])));

/** "N open" or "All resolved" over the posted findings; null when none was posted. */
export function openLine(findings: Finding[], resolved: ReadonlySet<string>): string | null {
  const posted = findings.filter((f) => f.posted);
  if (!posted.length) return null;
  const open = posted.filter((f) => !resolved.has(f.id)).length;
  return open ? `${open} open` : "All resolved";
}

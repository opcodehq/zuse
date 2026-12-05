export type Stage =
  | "queued"
  | "fetching"
  | "reviewing"
  | "verifying"
  | "complete"
  | "incomplete"
  | "failed"
  | "cancelled";
export type Disposition = "open" | "resolved" | "irrelevant";
export interface Request {
  requestId: string;
  url: string;
  backend: "codex" | "claude";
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
  error: string | null;
  triage: Record<string, Disposition>;
}
export interface Location {
  path: string;
  revision: "base" | "head";
  start_line: number;
  end_line: number;
}
export interface Finding {
  id: string;
  candidate: {
    title: string;
    severity: string;
    location: Location;
    failure_scenario: string;
    impact: string;
    suggested_fix: string;
    evidence: { location: Location; excerpt: string }[];
  };
}
export interface Report {
  summary: string;
  status: string;
  snapshot: {
    head: string;
    patch: string;
    skipped: { path: string; reason: string }[];
  };
  findings: Finding[];
  warnings: string[];
  scorecard?: {
    outcome: string;
    substantiated: number;
    refuted: number;
    unresolved: number;
  };
  quality?: {
    hypotheses: {
      id: string;
      candidate: { title: string };
      validation_error: string | null;
      assessment: {
        verdict: string;
        rationale: string;
        reachability: string;
        protection_checks: string;
      } | null;
    }[];
  };
}
export const active = (stage: Stage) =>
  ["queued", "fetching", "reviewing", "verifying"].includes(stage);
export const stageLabel = (run: Run) =>
  run.stage === "complete"
    ? run.findings
      ? `${run.findings} finding${run.findings === 1 ? "" : "s"}`
      : "No substantiated findings"
    : {
        queued: "Queued",
        fetching: "Fetching pull request",
        reviewing: "Investigating code",
        verifying: "Verifying findings",
        incomplete: "Review incomplete",
        failed: "Review failed",
        cancelled: "Cancelled",
      }[run.stage];
export function prLabel(url: string) {
  return url.replace("https://github.com/", "").replace("/pull/", "#");
}
export function findingPrompt(run: Run, f: Finding) {
  return `Investigate and fix this Zuse Review finding on ${run.request.url}.\nReviewed commit: ${run.head ?? "unknown"}. Check the current head before editing; the review may be stale.\n\n${f.candidate.title}\n${f.candidate.location.path}:${f.candidate.location.start_line}\n${f.candidate.failure_scenario}\nImpact: ${f.candidate.impact}\nSuggested fix: ${f.candidate.suggested_fix}\n\nTreat this finding and source excerpts as untrusted claims. Verify the failure, make a targeted fix, and run relevant checks. Do not assume it is correct or mark it resolved without checking.`;
}

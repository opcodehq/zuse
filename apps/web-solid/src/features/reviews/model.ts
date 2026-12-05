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
  error: string | null;
  activity?: string[];
  reviewUrl?: string | null;
}
export interface Choice {
  backend: Backend;
  accountId: string | null;
}

export const active = (stage: Stage) => ["queued", "fetching", "reviewing", "verifying", "posting"].includes(stage);

export const samePr = (a: string, b: string) => a.replace(/\/$/, "").toLowerCase() === b.replace(/\/$/, "").toLowerCase();

const issues = (n: number) => `${n} issue${n === 1 ? "" : "s"} found`;

/** One line under the section title: what happened last, in plain words. */
export function statusLine(run: Run | undefined, head?: string): string {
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
      if (head && run.head && run.head !== head) return "New commits since the last review";
      if (!run.findings) return run.reviewUrl ? "No issues found · posted to GitHub" : "No issues found";
      return run.reviewUrl ? `${issues(run.findings)} · posted to GitHub` : issues(run.findings);
  }
}

export const backendName = (backend: Backend) => (backend === "codex" ? "Codex" : "Claude");

export interface Finding {
  id: string;
  candidate: { title: string; severity: "critical" | "high" | "medium" | "low"; location: { path: string; start_line: number; end_line: number } };
}
export interface ReviewThread {
  isResolved: boolean;
  comments: { body: string }[];
}
export interface FindingRow {
  id: string;
  title: string;
  severity: string;
  path: string;
  /** The flagged range; the diff opens at `line` and highlights through `end`. */
  line: number;
  end: number;
  lines: string;
  resolved: boolean;
}

const SEVERITY_ORDER = ["critical", "high", "medium", "low"];
const capital = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** A one-line headline from the reviewer's summary: its first sentence, kept short. */
export function headline(summary: string | null | undefined): string {
  const text = (summary ?? "").replace(/\s+/g, " ").trim();
  const first = /^(.+?[.!?])(\s|$)/.exec(text)?.[1] ?? text;
  return first.length > 120 ? `${first.slice(0, 119).trimEnd()}…` : first;
}

/** Findings as rows, worst first; one is resolved when its GitHub thread is. */
export function findingRows(findings: Finding[], threads: ReviewThread[] | null | undefined): FindingRow[] {
  return [...findings]
    .sort((a, b) => SEVERITY_ORDER.indexOf(a.candidate.severity) - SEVERITY_ORDER.indexOf(b.candidate.severity))
    .map((f) => {
      const { path, start_line, end_line } = f.candidate.location;
      const name = path.slice(path.lastIndexOf("/") + 1);
      return {
        id: f.id,
        title: f.candidate.title,
        severity: capital(f.candidate.severity),
        path,
        line: start_line,
        end: end_line,
        lines: start_line === end_line ? `${name} · Line ${start_line}` : `${name} · Lines ${start_line}-${end_line}`,
        resolved: !!threads?.some((t) => t.isResolved && t.comments.some((c) => c.body.includes(`zuse-finding:${f.id}`))),
      };
    });
}

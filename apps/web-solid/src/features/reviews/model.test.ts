import assert from "node:assert/strict";
import { test } from "node:test";
import { active, statusLine, type Run } from "./model";
const run: Run = { id: "run", request: { requestId: "run", url: "https://github.com/acme/payments/pull/42", backend: "codex", accountId: null, model: null }, stage: "complete", createdAt: 0, updatedAt: 0, head: "a".repeat(40), summary: null, findings: 0, error: null };
test("status line says what happened and whether it reached GitHub", () => {
  assert.equal(statusLine(undefined), "Not reviewed yet");
  assert.equal(statusLine({ ...run, reviewUrl: "https://github.com/x" }), "No issues found · posted to GitHub");
  assert.equal(statusLine({ ...run, findings: 2, reviewUrl: "https://github.com/x" }), "2 issues found · posted to GitHub");
  assert.equal(statusLine({ ...run, findings: 1 }), "1 issue found");
  assert.equal(statusLine(run, "b".repeat(40)), "New commits since the last review");
  assert.equal(statusLine({ ...run, stage: "incomplete" }), "The last review didn't finish");
});
test("posting is still an active stage", () => {
  assert(active("posting"));
  assert(!active("complete"));
});
import { findingRows, headline } from "./model";
test("headline is the summary's first sentence", () => {
  assert.equal(headline("Refusal recovery can hide messages. The rest is fine."), "Refusal recovery can hide messages.");
  assert.equal(headline(null), "");
});
test("finding rows sort worst first and follow GitHub resolution", () => {
  const f = (id: string, severity: "high" | "medium", start: number, end: number) => ({ id, candidate: { title: id, severity, location: { path: "crates/ui/src/cloud.rs", start_line: start, end_line: end } } });
  const rows = findingRows([f("b", "medium", 5, 5), f("a", "high", 155, 160)], [{ isResolved: true, comments: [{ body: "x <!-- zuse-finding:b -->" }] }]);
  assert.deepEqual(rows.map((r) => [r.id, r.severity, r.lines, r.resolved]), [
    ["a", "High", "cloud.rs · Lines 155-160", false],
    ["b", "Medium", "cloud.rs · Line 5", true],
  ]);
  assert.deepEqual([rows[0]!.line, rows[0]!.end], [155, 160], "the diff opens at the first flagged line");
});

import { test } from "node:test";
import assert from "node:assert/strict";
import { autoLine, statusLine, type AutoReview, type Run } from "./model";

const auto = (phase: AutoReview["phase"], round = 0): AutoReview => ({ autoReview: true, fixReviewFindings: true, phase, round, maxRounds: 3 });
const run = (stage: Run["stage"], automatic: boolean, findings = 1) => ({ stage, automatic, findings, head: "a" }) as Run;

test("a running review says who started it, whatever happened before", () => {
  assert.equal(autoLine(auto("stopped", 3), run("reviewing", true)), "started automatically");
  assert.equal(autoLine(auto("idle"), run("reviewing", false)), null);
});

test("a finished review says what happens to its findings", () => {
  const done = run("complete", true);
  assert.equal(autoLine(auto("fixing", 1), done), "fixing, round 1 of 3");
  assert.equal(autoLine(auto("resolved", 1), done), "fixed in 1 round");
  assert.equal(autoLine(auto("stopped", 3), done), "stopped after 3 rounds of fixes");
  assert.equal(autoLine(auto("notFixed", 1), done), "the chat pushed no fix");
  assert.equal(autoLine(auto("waiting"), done), null);
  assert.equal(autoLine(null, done), null);
});

test("a clean review after fixes is one plain statement", () => {
  const clean = run("complete", true, 0);
  assert.equal(statusLine(clean, "a", auto("resolved", 1)), "All findings fixed in 1 round");
  assert.equal(autoLine(auto("resolved", 1), clean, "a"), null);
  assert.equal(statusLine(clean, "a", auto("idle")), "No inline findings");
});

test("newer commits say nothing about how the last findings ended", () => {
  for (const phase of ["resolved", "stopped", "notFixed"] as const) {
    assert.equal(statusLine(run("complete", true, 0), "b", auto(phase, 1)), "New commits since the last review");
    assert.equal(autoLine(auto(phase, 1), run("complete", true), "b"), null);
  }
  assert.equal(autoLine(auto("fixing", 1), run("complete", true), "b"), "fixing, round 1 of 3");
});

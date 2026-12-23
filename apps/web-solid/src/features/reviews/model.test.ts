import { test } from "node:test";
import assert from "node:assert/strict";
import { autoLine, type AutoReview, type Run } from "./model";

const auto = (phase: AutoReview["phase"], round = 0): AutoReview => ({ autoReview: true, fixReviewFindings: true, phase, round, maxRounds: 3 });
const run = (stage: Run["stage"], automatic: boolean) => ({ stage, automatic }) as Run;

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

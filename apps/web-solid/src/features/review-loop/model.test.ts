import assert from "node:assert/strict";
import test from "node:test";
import { chipLabel, roundSummary, type ReviewRound } from "./model";

const round = (change: Partial<ReviewRound>): ReviewRound => ({ round: 1, maxRounds: 2, reviewer: { harness: "codex" }, reviewerChatId: "r", state: "clean", ...change });

test("a round reads the same as in the engine", () => {
  assert.equal(roundSummary(round({ state: "findings", findings: 1, notes: 2 })), "1 finding sent to the agent, 2 notes");
  assert.equal(roundSummary(round({ state: "found", findings: 1, notes: 2 })), "1 finding waiting to be sent, 2 notes");
  assert.equal(roundSummary(round({ state: "interrupted", findings: 1, notes: 2 })), "Stopped by your message, 1 finding left, 2 notes");
  assert.equal(roundSummary(round({ state: "stopped" })), "Stopped");
  assert.equal(roundSummary(round({ notes: 1 })), "Clean, 1 note");
  assert.equal(roundSummary(round({ state: "capReached", round: 2, findings: 3 })), "Stopped after 2 rounds, 3 findings left");
  assert.equal(roundSummary(round({ state: "capReached", findings: 2, detail: "the agent changed nothing" })), "Stopped after 1 round: the agent changed nothing, 2 findings left");
  assert.equal(roundSummary(round({ state: "failed", detail: "Sign in first" })), "Review failed: Sign in first");
});

test("the chip names the round only while one runs", () => {
  assert.equal(chipLabel({ phase: "idle", round: 2, maxRounds: 2 }), "Review");
  assert.equal(chipLabel({ phase: "reviewing", round: 0, maxRounds: 2 }), "Reviewing 1 of 2");
  assert.equal(chipLabel({ phase: "fixing", round: 1, maxRounds: 3 }), "Fixing 1 of 3");
});

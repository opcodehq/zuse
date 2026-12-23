import { test } from "node:test";
import assert from "node:assert/strict";
import { evidenceSummary, imageNames, runNote, type EvidenceRun, type TurnEvidence } from "./evidence-text";

const run = (over: Partial<EvidenceRun> = {}): EvidenceRun => ({ id: "a", command: "make", kind: "command", status: "passed", attempts: 1, ...over });
const turn = (over: Partial<TurnEvidence>): TurnEvidence => ({ entryId: "e", outcome: "unknown", runs: [], ...over });

test("the summary leads with tests and names what failed beside them", () => {
  const tests = run({ kind: "tests" });
  assert.equal(evidenceSummary(turn({ outcome: "testsPassed", tests: { passed: 42, failed: 0 }, runs: [tests] })), "42 tests passed");
  assert.equal(evidenceSummary(turn({ outcome: "testsPassed", runs: [tests, run({ status: "failed" }), run()] })), "Tests passed · 1 of 2 commands failed");
  assert.equal(evidenceSummary(turn({ outcome: "testsFailed", tests: { passed: 42, failed: 2 }, runs: [tests] })), "2 of 44 tests failed");
  // Without the passing count a total would be made up.
  assert.equal(evidenceSummary(turn({ outcome: "testsFailed", tests: { passed: 0, failed: 1 }, runs: [tests] })), "1 test failed");
  assert.equal(evidenceSummary(turn({ outcome: "testsUnknown", runs: [tests] })), "Test result unknown");
  assert.equal(
    evidenceSummary(turn({ outcome: "testsPassed", tests: { passed: 1, failed: 0 }, runs: [tests], editedAfterTests: true })),
    "1 test passed · files changed after the tests ran",
  );
});

test("a turn without tests says so, and an unknown outcome claims nothing", () => {
  assert.equal(evidenceSummary(turn({ outcome: "nothingRan" })), "No tests or commands ran");
  assert.equal(evidenceSummary(turn({ outcome: "noTests", lookups: 2 })), "No tests ran");
  assert.equal(evidenceSummary(turn({ outcome: "noTests", runs: [run(), run(), run()] })), "Ran 3 commands · no tests");
  assert.equal(evidenceSummary(turn({ outcome: "commandsOnly", runs: [run({ status: "failed" })] })), "Ran 1 command · command failed");
  assert.equal(evidenceSummary(turn({ outcome: "imagesOnly" })), null);
  assert.equal(evidenceSummary(turn({ outcome: "someday", runs: [run()] })), "Ran 1 command");
});

test("each command says how it ended", () => {
  assert.equal(runNote(run({ kind: "tests", tests: { passed: 4, failed: 1, skipped: 2 }, status: "failed", attempts: 3 })), "1 failed · 4 passed · 2 skipped · ran 3 times");
  assert.equal(runNote(run({ status: "failed", exitCode: 2 })), "Exit code 2");
  assert.equal(runNote(run({ status: "failed" })), "Failed");
  assert.equal(runNote(run({ status: "background" })), "Still running");
  assert.equal(runNote(run()), "Done");
});

test("a test command never says it passed when it didn't", () => {
  assert.equal(runNote(run({ kind: "tests", tests: { passed: 0, failed: 0 } })), "No tests ran");
  assert.equal(runNote(run({ kind: "tests", status: "unknown" })), "Result unknown");
  assert.equal(runNote(run({ kind: "tests", status: "failed", exitCode: 1, tests: { passed: 4, failed: 0 } })), "4 passed · Exit code 1");
});

test("pictures that would share a name are numbered", () => {
  const image = (over: object = {}) => ({ id: "i", path: "/a.png", name: "", mimeType: "image/png", ...over });
  assert.deepEqual(imageNames([image()]), ["Screenshot"]);
  assert.deepEqual(imageNames([image(), image({ name: "cart.png" }), image()]), ["Screenshot 1", "cart.png", "Screenshot 2"]);
});

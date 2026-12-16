import { test } from "node:test";
import assert from "node:assert/strict";
import { edit, merged, receive, resolve, settle } from "./drafts-model";
import { historyDetail, machineErrorText, minutesToSeconds, personalProblem, personalRecipe, revisionConflict, savedNotice, sharedProblem, skillSummary } from "./machine-model";

const saved = { setupScript: "a", instructions: "b", setupTimeoutSeconds: 1800 };

test("edits made over an older version keep the person's text", () => {
  const draft = edit(null, saved, 3, { instructions: "mine" });
  assert.deepEqual(draft, { base: saved, revision: 3, edits: { instructions: "mine" }, conflicts: [] });
  assert.equal(edit(draft, saved, 3, { instructions: "b" }), null, "typing it back leaves nothing to save");
  // Someone else changed a different field: the next save expects the new revision.
  const elsewhere = { ...saved, setupScript: "theirs" };
  const moved = receive(draft, elsewhere, 4)!;
  assert.deepEqual([moved.revision, moved.conflicts], [4, []]);
  assert.deepEqual(merged(moved, elsewhere), { ...elsewhere, instructions: "mine" });
  // The same field changed on both sides.
  const theirs = { ...saved, instructions: "theirs" };
  const clash = receive(draft, theirs, 4)!;
  assert.deepEqual([clash.revision, clash.conflicts, clash.edits], [3, ["instructions"], { instructions: "mine" }]);
  assert.deepEqual(receive(clash, theirs, 4)!.conflicts, ["instructions"], "polling again changes nothing");
  assert.deepEqual(resolve(clash, theirs, 4, true), { base: theirs, revision: 4, edits: { instructions: "mine" }, conflicts: [] });
  assert.equal(resolve(clash, theirs, 4, false), null);
  // Typed while a save ran.
  const saving = edit(draft, saved, 3, { instructions: "mine and more" });
  assert.deepEqual(settle(saving, { ...saved, instructions: "mine" }, 4)!.edits, { instructions: "mine and more" });
  assert.equal(settle(draft, { ...saved, instructions: "mine" }, 4), null);
});
test("limits match the server's", () => {
  assert.equal(sharedProblem(saved), null);
  assert.match(sharedProblem({ ...saved, setupScript: "é".repeat(33_000) })!, /64 KiB/);
  assert.match(sharedProblem({ ...saved, setupTimeoutSeconds: 30 })!, /1 to 60/);
  assert.match(sharedProblem({ ...saved, setupTimeoutSeconds: minutesToSeconds("1.5") })!, /1 to 60/);
  assert.equal(minutesToSeconds(" 45 "), 2700);
  const skill = (name: string) => ({ name, content: "x" });
  assert.equal(personalProblem({ instructions: "", skills: [skill("review-pr"), skill("a_b")] }), null);
  assert.match(personalProblem({ instructions: "", skills: [skill("a"), skill("a")] })!, /unique/);
  assert.match(personalProblem({ instructions: "", skills: [skill("-a")] })!, /lowercase/);
  assert.match(personalProblem({ instructions: "", skills: Array.from({ length: 65 }, (_, i) => skill(`s${i}`)) })!, /up to 64/);
  assert.deepEqual(personalRecipe({ instructions: "hi", skills: [] }), { version: 1, setupScript: "", skills: [], instructions: "hi", files: [], setupTimeoutSeconds: 1800 });
});
test("copy", () => {
  const recipe = { version: 1, setupScript: "", skills: [], instructions: "", files: [], setupTimeoutSeconds: 1800 };
  assert.equal(savedNotice(recipe, "none"), "Saved. Computers use the standard machine.");
  assert.equal(savedNotice({ ...recipe, setupScript: "x" }, "queued"), "Saved. Your setup script runs once your machine image is built.");
  assert.equal(skillSummary("---\nname: a\ndescription: Reviews a PR\n---"), "Reviews a PR");
  assert.equal(skillSummary("one\ntwo"), "2 lines");
  assert.equal(historyDetail({ revision: 3, createdAt: 0, byYou: true, restoredFrom: 1, summary: "Setup script" }, "Jun 3"), "Jun 3 · by you · restored version 1 · Setup script");
  assert.ok(revisionConflict("Cloud couldn't do this right now (machine_revision_changed). Try again."));
  assert.ok(!machineErrorText("machine_revision_changed").includes("_"));
});

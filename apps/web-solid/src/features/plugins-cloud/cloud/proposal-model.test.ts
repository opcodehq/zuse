import { test } from "node:test";
import assert from "node:assert/strict";
import { buildSteps, draftPending, draftSummary, durationCopy, failedStep, fixMessage, hunks, latestBuild, latestDraft, lineDiff, type Proposal, type ProposalCard, type ProposalView, refusalCopy, specProposals } from "./proposal-model";

const id = (char: string) => `msp_${char.repeat(32)}`;
const view = (change: Partial<Proposal> = {}, machine: Partial<ProposalView["machine"]> = {}, canApply = true): ProposalView => ({
  canApply,
  proposal: { proposalId: id("a"), chatId: "c", baseRevision: 1, currentSetupScript: "a\n", setupScript: "a\nb\n", currentRepositories: ["github.com/acme/api"], repositories: ["github.com/acme/api", "github.com/acme/web"], notes: "", state: "proposed", createdAt: 1, ...change },
  machine: { revision: 1, createdAt: 0, imageState: "ready", recipe: { version: 1, setupScript: "a\n", skills: [], instructions: "", files: [], setupTimeoutSeconds: 1800 }, ...machine },
});
const card = (value: ProposalView | null, more: Partial<ProposalCard> = {}): ProposalCard => ({ view: value, busy: false, error: null, ...more });

test("reads proposal ids from a spec and from saved transcripts", () => {
  assert.deepEqual(specProposals(`root = MachineImageProposal("${id("a")}")`), [id("a")]);
  const saved = JSON.stringify([{ spec: `root = MachineImageProposal("${id("a")}")` }, { spec: `root = MachineImageProposal("${id("b")}")` }, { spec: `root = MachineImageProposal("${id("a")}")` }]);
  assert.deepEqual(specProposals(saved), [id("a"), id("b")]);
  assert.deepEqual(specProposals('root = MachineImageProposal("msp_x")'), []);
});
test("summarises a draft", () => {
  assert.equal(draftSummary(view().proposal, "a"), "Script changed · +1/−0 repos");
  assert.equal(draftSummary(view({ setupScript: "a", repositories: ["github.com/acme/api"] }).proposal, "a\n"), "No changes");
  assert.deepEqual(lineDiff("a\nb\nc", "a\nx\nc").map(line => line.kind), ["same", "removed", "added", "same"]);
  const long = Array.from({ length: 20 }, (_, i) => `l${i}`);
  const shown = hunks(lineDiff(long.join("\n"), long.map((line, i) => (i === 2 || i === 17 ? "new" : line)).join("\n")));
  assert.equal(shown.filter(line => line === null).length, 1);
  assert.deepEqual(hunks(lineDiff("a", "a")), []);
});
test("offers only the newest draft, once everything is read", () => {
  const older = card(view());
  const newer = card(view({ createdAt: 2 }));
  assert.equal(latestDraft(["1", "2"], { 1: older, 2: newer })?.id, "2");
  assert.equal(latestDraft(["1", "2"], { 1: older, 2: card(null) }), null, "a newer draft may still be loading");
  assert.equal(latestDraft(["1", "2"], { 1: older, 2: card(view({ createdAt: 2, state: "discarded" })) }), null, "an older draft never comes back");
  assert.equal(latestDraft(["1"], { 1: card(view({}, {}, false)) }), null, "viewers can't apply");
  const applied = view({ setupScript: "a", repositories: ["github.com/acme/api"] });
  assert.equal(draftPending(applied), false);
  assert.equal(latestDraft(["1"], { 1: card(applied, { error: "no" }) })?.id, "1", "a refused rebuild stays visible");
  assert.equal(latestBuild(["1", "2"], { 1: card(view({ state: "applied" }, { image: { state: "ready" } })), 2: newer })?.id, "1");
});
test("build steps", () => {
  const steps = buildSteps({ state: "building", phase: "retire-builder", startedAt: 1000 }, 0, [["setup", 5000], ["capture", 9000]], 12_000);
  assert.ok(!steps.some(step => step.label === "Adding repositories"));
  assert.deepEqual(steps.map(step => step.mark), ["done", "done", "done", "done", "current", "upcoming", "upcoming"]);
  assert.equal(steps[1]!.elapsed, 4000);
  assert.equal(steps[2]!.elapsed, 4000);
  assert.equal(steps[4]!.elapsed, 3000);
  const failed = buildSteps({ state: "failed", error: "user_image_setup_failed" }, 1, [], 0);
  assert.deepEqual(failed.slice(0, 4).map(step => step.mark), ["done", "done", "failed", "upcoming"]);
  assert.equal(failedStep("user_image_repository_clone_failed"), "Adding repositories");
  assert.equal(failedStep("other"), null);
  assert.deepEqual([45_000, 192_000, 3_840_000].map(durationCopy), ["45s", "3m 12s", "1h 4m"]);
});
test("messages", () => {
  assert.equal(fixMessage("Running setup script", "It exited.", "one\ntwo\n"), "The machine image build failed at \"Running setup script\": It exited.\n\nEnd of the build log:\n```\none\ntwo\n```\n\nPlease fix the setup script, test it with test_setup_script and update the draft. I'll press Rebuild.");
  assert.ok(fixMessage(null, "It stopped.", null).startsWith("The machine image build failed: It stopped.\n\nPlease"));
  assert.equal(refusalCopy("Cloud (machine_setup_proposal_superseded)."), "A newer draft replaced this one.");
  assert.equal(refusalCopy("boom"), "The image change didn't go through. Try again.");
});

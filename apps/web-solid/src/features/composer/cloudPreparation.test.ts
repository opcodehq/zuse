import assert from "node:assert/strict";
import test from "node:test";
import { preparationIssue, preparationProgress, RECOVERY, rejectedStart } from "./cloudPreparation";

test("stages report only what the server said, side by side when they run together", () => {
  const started = preparationProgress({ state: "starting", startupPhase: "booting" });
  assert.deepEqual([started.title, started.next, started.busy], ["Starting computer", "Next: repository sync", true]);
  const both = preparationProgress({ state: "starting", startupPhase: "syncing-repository", preparation: { environment: { state: "running" } } });
  assert.equal(both.title, "Syncing repository · Preparing environment");
  assert.equal(both.next, "Next: prepare agent access");
  assert.equal(preparationProgress({ state: "ready" }).visible, false);
  assert.equal(preparationProgress({ state: "paused" }).visible, false);
});

test("a known failure names itself and where to fix it", () => {
  const progress = preparationProgress({ state: "failed", statusCode: "cloud_subscription_required" });
  assert.deepEqual([progress.title, progress.failed, progress.busy], ["Compute access required", true, false]);
  assert.equal(RECOVERY[preparationIssue("cloud_subscription_required")!.recovery]?.label, "Review compute access");
  assert.equal(RECOVERY[preparationIssue("agent_start_failed")!.recovery], null);
  assert.equal(preparationProgress({ state: "failed" }).title, "Computer preparation needs attention");
  assert.equal(preparationIssue("something_new"), null);
});

test("only a rejected start can be asked for again", () => {
  const row = { state: "rejected", errorCode: "cloud_provider_rejected", retryAvailable: true, operationId: "op" };
  assert.equal(rejectedStart({ allocationRecovery: row }), "op");
  assert.equal(rejectedStart({ allocationRecovery: { ...row, retryAvailable: false } }), null);
});

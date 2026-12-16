import { test } from "node:test";
import assert from "node:assert/strict";
import { advance, back, type Facts, type Flow, newFlow, previous, skip, steps, sync, workspaceSuggestion } from "./flow";

const fresh: Facts = { signedIn: true, hasWorkspace: false, canInvite: null, canPay: null, subscribed: null, repositories: 0 };
const named: Facts = { ...fresh, hasWorkspace: true, canInvite: true, canPay: true, subscribed: false };
const walk = (flow: Flow, facts: Facts) => {
const seen = [flow.step];
for (let next = sync(advance(flow, facts), facts); !next.finished; next = sync(advance(next, facts), facts)) seen.push(next.step);
return seen;
};

test("stays on sign-in until signed in", () => {
  assert.equal(sync(newFlow(), { ...fresh, signedIn: false }).step, "sign-in");
  assert.equal(sync(newFlow(), fresh).step, "workspace");
});
test("a new owner names a workspace, invites, connects, then chooses a plan", () => {
  const flow = sync({ ...newFlow(), created: true }, named);
  assert.equal(flow.step, "invite");
  assert.deepEqual(walk(flow, named), ["invite", "repositories", "agents", "anywhere", "plan", "first-task"]);
});
test("a plan bought here is shown as active, then builds the base computer", () => {
  const paid = { ...named, subscribed: true, repositories: 2 };
  const flow: Flow = { ...newFlow(), step: "plan", checkout: true };
  assert.equal(sync(flow, paid).step, "plan");
  assert.equal(advance(flow, paid).step, "base-computer");
  assert.equal(advance(advance(flow, paid), paid).finished, true);
});
test("a plan already active is walked past", () => {
  const paid = { ...named, subscribed: true, repositories: 1 };
  assert.equal(sync(advance({ ...newFlow(), step: "anywhere" }, paid), paid).step, "base-computer");
  // Its state arriving while the plan step is open moves on too.
  assert.equal(sync({ ...newFlow(), step: "plan" }, paid).step, "base-computer");
});
test("declining a plan ends with a first task", () => {
  const declined = skip({ ...newFlow(), step: "plan" }, named);
  assert.deepEqual([declined.step, declined.noPlan], ["first-task", true]);
});
test("a member who joined only connects their own subscriptions", () => {
  const member = { ...named, canInvite: false, canPay: false, subscribed: true, repositories: 4 };
  const flow = sync({ ...newFlow(), joined: true }, member);
  assert.equal(flow.step, "agents");
  assert.equal(advance(flow, member).finished, true);
});
test("a billing admin who joins an unpaid workspace can still pay", () => {
  assert.ok(steps({ ...newFlow(), joined: true }, named).includes("plan"));
});
test("inviting waits for the role instead of being walked past", () => {
  assert.equal(sync({ ...newFlow(), created: true }, { ...named, canInvite: null }).step, "invite");
  assert.equal(sync({ ...newFlow(), created: true }, { ...named, canInvite: false }).step, "repositories");
});
test("back skips what is already done", () => {
  const flow: Flow = { ...newFlow(), step: "repositories", created: true };
  assert.equal(back(flow, named).step, "invite");
  assert.equal(previous({ ...flow, created: false }, named), null);
});
test("the workspace step cannot be skipped", () => {
  const flow: Flow = { ...newFlow(), step: "workspace" };
  assert.deepEqual(skip(flow, fresh), flow);
});
test("the workspace name starts from the person", () => {
  assert.equal(workspaceSuggestion({ name: "Ada Lovelace", email: "ada@example.com" }), "Ada Lovelace");
  assert.equal(workspaceSuggestion({ name: " ", email: "ada@example.com" }), "ada");
  assert.equal(workspaceSuggestion(null), "");
});

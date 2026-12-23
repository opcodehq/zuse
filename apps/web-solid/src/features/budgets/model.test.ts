import assert from "node:assert/strict";
import { test } from "node:test";
import { amount, type BudgetRow, type BudgetStatus, noticeCopy, overWorkspace, parseAmount, usageRows, withMember, withWorkspace } from "./model";

const row = (scope: BudgetRow["scope"], spentMicros: number, limitMicros?: number, more: Partial<BudgetRow> = {}): BudgetRow => ({ scope, spentMicros, limitMicros, atLimit: "pause", ...more });
const status = (more: Partial<BudgetStatus> = {}): BudgetStatus => ({
  revision: 3, month: "2026-12", resetsAt: Date.UTC(2027, 0, 1), canEdit: true, workspace: row("workspace", 0), members: [], interns: [], ...more,
});

test("amounts are dollars, blank is none, anything else is refused", () => {
  assert.equal(parseAmount(" $1,250.5 "), 1_250_500_000);
  assert.equal(parseAmount(""), null);
  for (const bad of ["-1", "1.234", "ten", ".", "1000001", "1e3"]) assert.equal(parseAmount(bad), undefined);
  assert.equal(amount(50_000_000), "$50");
  assert.equal(amount(12_400_000), "$12.40");
});

test("Usage lists nothing until there is a budget", () => {
  assert.deepEqual(usageRows(null, () => undefined), []);
  assert.deepEqual(usageRows(status({ workspace: row("workspace", 9e6), members: [row("member", 9e6, undefined, { id: "a" })] }), () => undefined), []);
});

test("Usage puts the workspace first, then you, then the highest spend", () => {
  const rows = usageRows(status({
    membershipId: "me", workspace: row("workspace", 60e6, 100e6),
    members: [row("member", 5e6, 10e6, { id: "ada", name: "Ada" }), row("member", 40e6, 80e6, { id: "bo", name: "Bo", cappedMicros: 70e6 }), row("member", 1e6, undefined, { id: "me" })],
    interns: [row("intern", 1e6, 1e6, { id: "i1" }), row("intern", 0, 1e6, { id: "gone" })],
  }), id => (id === "i1" ? "Scout" : undefined));
  assert.deepEqual(rows.map(r => r.name), ["Workspace", "You", "Bo", "Ada", "Scout"]);
  assert.equal(rows[2]!.detail, "Workspace budget leaves $30.00");
  assert.equal(rows[4]!.detail, "New work is paused until tomorrow");
});

test("the notice says who can raise a budget that paused work", () => {
  const notice = { id: "n", scope: "workspace" as const, spentMicros: 50e6, limitMicros: 50e6, reached: true, paused: true };
  assert.equal(noticeCopy(status()), null);
  assert.ok(noticeCopy(status({ notice }))!.subtitle.endsWith("$50. New messages wait until January 1."));
  assert.ok(noticeCopy(status({ notice, canEdit: false }))!.subtitle.endsWith("New messages wait until January 1 or an admin raises it."));
  assert.ok(noticeCopy(status({ notice }), true)!.subtitle.endsWith("No new messages until January 1."), "the cloud refuses rather than queues");
  assert.equal(noticeCopy(status({ notice: { ...notice, spentMicros: 49.9e6, reached: false, paused: false } }))!.title, "Workspace budget is 99% used");
});

test("changing one budget keeps the others", () => {
  const now = status({ workspace: row("workspace", 0, 100e6), members: [row("member", 0, 10e6, { id: "ada", atLimit: "notify" }), row("member", 0, undefined, { id: "bo" })] });
  const ada = { membershipId: "ada", limitMicros: 10e6, atLimit: "notify" as const };
  assert.deepEqual(withWorkspace(now, null, "notify"), { expectedRevision: 3, workspace: null, members: [ada] });
  assert.deepEqual(withMember(now, "bo", 5e6, "pause").members, [ada, { membershipId: "bo", limitMicros: 5e6, atLimit: "pause" }]);
  assert.deepEqual(withMember(now, "ada", null, "pause"), { expectedRevision: 3, workspace: { limitMicros: 100e6, atLimit: "pause" }, members: [] });
  assert.equal(overWorkspace(now, 150e6), "The workspace budget is $100, so work stops there first.");
  assert.equal(overWorkspace(now, 50e6), null);
});

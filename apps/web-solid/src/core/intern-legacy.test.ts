import assert from "node:assert/strict";
import { test } from "node:test";
import { preferencesFromWire, targetToWire, wireRequest } from "./intern-legacy";
import { M } from "./methods";

test("renamed Intern methods go out under their pre-rename names and fields", () => {
  const owner = { type: "intern" };
  const sent = wireRequest(M.CONTROL_INTERN_COMMAND, {
    internId: "z",
    action: { type: "updateIssue", issueId: "i", details: { title: "T", owner } },
  });
  assert.equal(sent.method, "ZapperCommand");
  assert.deepEqual(sent.params, { zapperId: "z", action: { type: "updateIssue", issueId: "i", details: { title: "T", owner: { type: "zapper" } } } });
  assert.equal(wireRequest(M.CONTROL_WATCH_INTERNS, {}).method, "WatchZappers");
  assert.equal(wireRequest(M.INTERN_USAGE_SUMMARY, { internId: "z" }).method, "ZapperUsageSummary");
  const other = { chatId: "c" };
  assert.equal(wireRequest(M.MUTATE, other).params, other);
});

test("attention reads either name and writes the pre-rename one", () => {
  assert.deepEqual(targetToWire({ kind: "intern", homeDeviceId: "d", internId: "z" }), { kind: "zapper", homeDeviceId: "d", zapperId: "z" });
  assert.deepEqual(targetToWire({ kind: "thread", threadId: "t" }), { kind: "thread", threadId: "t" });
  const read = preferencesFromWire({
    revision: 1,
    attention: [{ target: { kind: "zapper", homeDeviceId: "d", zapperId: "z" }, policy: { mode: "settled", changeId: "c" } }],
    zapperBindings: [{ chatId: "zapper-z-0", homeDeviceId: "d", zapperId: "z", role: "captain" }],
  }) as { attention: { target: unknown }[]; internBindings: unknown[] };
  assert.deepEqual(read.attention[0]!.target, { kind: "intern", homeDeviceId: "d", internId: "z" });
  assert.deepEqual(read.internBindings, [{ internId: "z", chatId: "zapper-z-0", homeDeviceId: "d", role: "captain" }]);
});

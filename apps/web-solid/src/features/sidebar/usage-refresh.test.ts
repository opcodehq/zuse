import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { FRESH_MS, RETRY_MS, retryAfterOwnerChange, turnEnded, usageStale, workingCount } from "./usage-refresh";

describe("usage refresh rules", () => {
  test("complete usage is stale after a minute, not before", () => {
    assert.equal(usageStale(FRESH_MS - 1, false), false);
    assert.equal(usageStale(FRESH_MS, false), true);
  });

  test("missing usage is retried after a few seconds", () => {
    assert.equal(usageStale(RETRY_MS - 1, true), false);
    assert.equal(usageStale(RETRY_MS, true), true);
  });

  test("only working sessions are counted", () => {
    const sessions = { a: { status: "working" }, b: { status: "idle" }, c: undefined, d: { status: "working" }, e: { status: "awaitingInput" } };
    assert.equal(workingCount(sessions), 2);
  });

  test("a turn ends only when the working count drops", () => {
    assert.equal(turnEnded(2, 1), true);
    assert.equal(turnEnded(1, 0), true);
    assert.equal(turnEnded(1, 1), false);
    assert.equal(turnEnded(0, 1), false);
  });

  test("a new call follows only when the owner changed during the call", () => {
    assert.equal(retryAfterOwnerChange("", "a\u0000"), true);
    assert.equal(retryAfterOwnerChange("a\u0000", ""), true);
    assert.equal(retryAfterOwnerChange("a\u0000", "a\u0000"), false);
  });
});

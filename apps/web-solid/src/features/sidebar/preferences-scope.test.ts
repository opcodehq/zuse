import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { PreferencesScope } from "./preferences-scope";

const snap = (revision: number, owner: string) => ({ revision, owner });

describe("sidebar preferences scope", () => {
  test("an old reply after an in-place account change never restores old policies or blocks the new snapshot", () => {
    const gate = new PreferencesScope<{ revision: number; owner: string }>();
    assert.equal(gate.bind(1, "account-a"), "attached");
    const a = gate.token;
    assert.ok(gate.accept(snap(40, "a"), a));
    // A mutation started in scope A is still in flight when the account changes in place.
    assert.equal(gate.bind(1, "account-b"), "switched");
    assert.equal(gate.confirmed, null, "nothing confirmed carries over");
    const b = gate.token;
    assert.notEqual(a, b);
    // Its late reply (higher revision) is ignored entirely...
    assert.equal(gate.accept(snap(41, "a"), a), false);
    assert.equal(gate.confirmed, null);
    // ...and the new scope's first, low-revision snapshot is accepted.
    assert.ok(gate.accept(snap(1, "b"), b));
    assert.deepEqual(gate.confirmed, snap(1, "b"));
    assert.equal(gate.accept(snap(0, "b"), b), false, "older frames of the same binding never win");
  });

  test("a same-scope reconnect rebinds; old attachment replies are ignored and revisions restart", () => {
    const gate = new PreferencesScope<{ revision: number; owner: string }>();
    gate.bind(1, "account-a");
    const old = gate.token;
    gate.accept(snap(30, "a"), old);
    gate.detach();
    assert.equal(gate.accept(snap(31, "a"), old), false);
    assert.equal(gate.bind(2, "account-a"), "attached", "same scope: undecided changes are kept");
    assert.equal(gate.bind(2, "account-a"), "same");
    assert.ok(gate.accept(snap(2, "a"), gate.token), "revisions are per attachment");
    assert.equal(gate.bind(3, "account-c"), "switched", "a different account across a reconnect");
  });
});

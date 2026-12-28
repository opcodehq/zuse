import { test } from "node:test";
import assert from "node:assert/strict";
import { flush } from "solid-js";
import { holdsReference, refuseReferences } from "./secretReference";
import { setState } from "./store";

test("a reference is found quoted or after a scheme, and in no other text", () => {
  for (const value of ["op://Work/Example API/key", ' "op://Work/Example/key" ', "Bearer op://Work/Example/key", "op://unfinished"]) assert.equal(holdsReference(value), true, value);
  for (const value of ["", "made-up-key", "it is op://Work/Example/key", "https://example.com/op://Work"]) assert.equal(holdsReference(value), false, value);
});

test("only a computer that knows references is given one", () => {
  setState(draft => {
    draft.localDeviceId = "new";
    draft.devices.new = { id: "new", name: "New", capabilities: ["secret-references-v1"] } as (typeof draft.devices)[string];
    draft.devices.old = { id: "old", name: "Old" } as (typeof draft.devices)[string];
  });
  flush();
  const reference = "op://Work/Example/key";
  assert.equal(refuseReferences([reference]), null);
  assert.equal(refuseReferences([reference], "new"), null);
  assert.equal(refuseReferences(["made-up-key"], "old"), null);
  assert.equal(refuseReferences(["made-up-key", reference], "old")?.id, "secrets-reference_outdated");
  assert.notEqual(refuseReferences([reference], "unknown"), null);
});

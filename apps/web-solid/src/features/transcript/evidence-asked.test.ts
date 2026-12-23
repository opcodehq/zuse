import { test } from "node:test";
import assert from "node:assert/strict";
import { Asked } from "./evidence-asked";

test("a reply is asked about again once something else follows it", () => {
  const asked = new Asked();
  assert.ok(asked.ask("half", "working"));
  assert.ok(!asked.ask("half", "working"));
  // The turn's second half starts before the first answer comes back.
  assert.ok(asked.ask("half", "rest"));
  assert.ok(!asked.current("half", "working"), "the late answer is dropped");
  assert.ok(asked.current("half", "rest"));
  assert.ok(!asked.ask("half", "rest"));
});

test("a failed question can be asked again, but not one that was replaced", () => {
  const asked = new Asked();
  asked.ask("a", "idle");
  asked.forget("a", "idle");
  assert.ok(asked.ask("a", "idle"));
  asked.ask("a", "working");
  asked.forget("a", "idle");
  assert.ok(!asked.ask("a", "working"));
});

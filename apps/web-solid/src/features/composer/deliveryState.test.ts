import assert from "node:assert/strict";
import test from "node:test";
import type { SessionMessageEntry } from "@/core/protocol";
import { assetRef, readAdmissions, responseStarted, unknownRow } from "./deliveryState";

const row = (commandId: string, createdAt: number, extra = {}) => ({ commandId, messageId: `m-${commandId}`, text: "hello", attachments: [], createdAt, ...extra });
const entry = (id: string, role: "user" | "assistant", text = "x") => ({ id, role, parts: [{ kind: "text", id: "t", text }], createdAt: 0, deviceId: "d" }) as SessionMessageEntry;

test("the newest unreviewed unknown message shows; reviewed ones don't come back", () => {
  const rows = [row("a", 1, { executionState: "outcome-unknown" }), row("b", 2, { executionState: "outcome-unknown" }), row("c", 3, { executionState: "outcome-unknown", unknownReviewed: true })];
  assert.equal(readAdmissions(rows, new Set()).unknown?.command, "b");
  assert.equal(readAdmissions(rows, new Set(["b"])).unknown?.command, "a");
  assert.deepEqual(readAdmissions(null, new Set()), { unknown: null, failed: null });
});

test("only the newest message's failure is named, and only for a known reason", () => {
  const failed = row("a", 1, { executionState: "failed", failureClass: "model_capacity" });
  assert.equal(readAdmissions([failed], new Set()).failed?.wording?.title, "Model at capacity");
  assert.equal(readAdmissions([failed, row("b", 2, { executionState: "completed" })], new Set()).failed, null);
  assert.equal(readAdmissions([{ ...failed, failureClass: "unknown" }], new Set()).failed, null);
});

test("a message that got a reply is never offered again", () => {
  const item = readAdmissions([row("a", 1, { executionState: "outcome-unknown" })], new Set()).unknown!;
  assert.deepEqual(unknownRow(item, false), { title: "Didn't go through", subtitle: "“hello”", retry: true, dismiss: "Discard" });
  assert.deepEqual(unknownRow(item, true), { title: "Couldn't confirm this message", subtitle: "It may have run. Check its reply.", retry: false, dismiss: "Dismiss" });
  assert.equal(unknownRow({ ...item, message: null }, false).title, "Couldn't confirm the last action");
});

test("a reply counts only after that message and before the next one", () => {
  assert.equal(responseStarted([entry("m", "user"), entry("r", "assistant")], "m"), true);
  assert.equal(responseStarted([entry("m", "user"), entry("r", "assistant", " ")], "m"), false);
  assert.equal(responseStarted([entry("m", "user"), entry("n", "user"), entry("r", "assistant")], "m"), false);
});

test("stored files keep their record in the reference", () => {
  const ref = assetRef({ assetId: "a1", originalName: "a/b.png", sizeBytes: 3 })!;
  const [, encoded, name] = /^cloud-asset:\/\/([^/]+)\/(.+)$/.exec(ref)!;
  assert.equal(name, "a_b.png");
  assert.equal(JSON.parse(atob(encoded!.replace(/-/g, "+").replace(/_/g, "/"))).assetId, "a1");
  assert.equal(assetRef({ path: "/x" }), null);
});

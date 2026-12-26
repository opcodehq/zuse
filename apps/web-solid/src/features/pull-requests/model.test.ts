import assert from "node:assert/strict";
import { test } from "node:test";
import type { ChangeRequestListItem } from "@/features/workspace/types";
import { board, groupOf, statusText } from "./model";

const item = (number: number, extra: Partial<ChangeRequestListItem> = {}): ChangeRequestListItem => ({
  number, title: `Change ${number}`, url: `https://example.test/${number}`, state: "open", isDraft: false, author: { login: "ada" },
  additions: number, deletions: 0, updatedAt: `2026-01-0${number}T00:00:00Z`, ...extra,
  });

test("groups follow desktop's assessment", () => {
  assert.equal(groupOf(item(1)), "Awaiting review");
  assert.equal(groupOf(item(1, { reviewDecision: "approved" })), "Approved");
  assert.equal(groupOf(item(1, { reviewDecision: "approved", mergeability: "conflicting" })), "Needs attention");
  assert.equal(groupOf(item(1, { ci: { state: "failed", totalCount: 2 } })), "Needs attention");
  assert.equal(groupOf(item(1, { isDraft: true, ci: { state: "failed", totalCount: 2 } })), "Drafts");
  assert.equal(groupOf(item(1, { state: "merged" })), "Merged");
});

test("status words leave CI to its own label", () => {
  assert.equal(statusText(item(1, { ci: { state: "failed", totalCount: 1 }, reviewDecision: "changesRequested" })), "Changes requested");
  assert.equal(statusText(item(1, { isDraft: true, reviewDecision: "approved" })), "Draft · Approved");
});

test("search and sort", () => {
  const rows = [item(1), item(3), item(2, { title: "Fix login", author: { login: "grace" } })];
  assert.deepEqual(board(rows, "", "updated")[0]!.items.map(row => row.number), [3, 2, 1]);
  assert.deepEqual(board(rows, "login grace", "updated")[0]!.items.map(row => row.number), [2]);
  assert.deepEqual(board(rows, "#3", "changes")[0]!.items.map(row => row.number), [3]);
  assert.deepEqual(board(rows, "nothing", "updated"), []);
});

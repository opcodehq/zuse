import { test } from "node:test";
import assert from "node:assert/strict";
import { variableRows } from "./environment-rows";

test("numbered ports share a row after the base port", () => {
  const variables = [
    { name: "ZUSE_WORKTREE_NAME", value: "calm-otter" },
    { name: "ZUSE_PORT_COUNT", value: "3" },
    { name: "ZUSE_PORT", value: "20010" },
    { name: "ZUSE_PORT_1", value: "20011" },
    { name: "ZUSE_PORT_2", value: "20012" },
  ];
  assert.deepEqual(variableRows({ ports: [20010, 20011, 20012], variables }), [
    { name: "ZUSE_PORT", value: "20010" },
    { name: "ZUSE_PORT_1–2", value: "20011–20012" },
    { name: "ZUSE_WORKTREE_NAME", value: "calm-otter" },
  ]);
  assert.deepEqual(variableRows({ ports: [], variables: variables.slice(0, 1) }), [{ name: "ZUSE_WORKTREE_NAME", value: "calm-otter" }]);
});

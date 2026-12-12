import assert from "node:assert/strict";
import { test } from "node:test";
import { summaryBlock } from "./summary-block";

test("reads display-only blocks without interpreting labels as code or keys", () => {
  assert.deepEqual(summaryBlock('root = List(["value: before", "key: after"])'), {
    kind: "List", items: ["value: before", "key: after"],
  });
  assert.deepEqual(summaryBlock('root = KeyValue([{key: "Status", value: "Not run"}])'), {
    kind: "KeyValue", pairs: [{ key: "Status", value: "Not run" }],
  });
  assert.deepEqual(summaryBlock('root = BarChart("Latency", [{label: "After", value: 0}], "ms")'), {
    kind: "BarChart", title: "Latency", points: [{ label: "After", value: 0 }], unit: "ms",
  });
});

test("falls back for unsupported, ambiguous, or unbounded content", () => {
  for (const spec of [
    'root = Form(["Choice"])',
    'root = List([alert("hello")])',
    'root = List(["first"])\nnext = List(["second"])',
    'root = KeyValue([{key: "one"}])',
    'root = BarChart("Unknown", [{label: "A", value: -2}])',
    'root = BarChart("Unknown", [{label: "A", value: 1e999}])',
    `root = List(${JSON.stringify(Array(101).fill("row"))})`,
  ]) assert.equal(summaryBlock(spec), null);
});

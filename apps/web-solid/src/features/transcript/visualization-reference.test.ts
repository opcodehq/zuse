import { test } from "node:test";
import assert from "node:assert/strict";
import { visualizationReference } from "./visualization-reference";

test("complete standalone file references, including spaces and wide mode", () => {
  assert.deepEqual(visualizationReference('\uE200visualize\uE202{"path":"/tmp/a file.html","mode":"wide"}\uE201\n'), { path: "/tmp/a file.html", wide: true });
  assert.deepEqual(visualizationReference('\uE200visualize\uE202{"path":"/tmp/a.HTM"}\uE201'), { path: "/tmp/a.HTM", wide: false });
});

test("incomplete, malformed, unsafe paths and code examples do not request files", () => {
  for (const text of [
    '\uE200visualize\uE202{"path":"/tmp/a.html"}',
    '\uE200visualize\uE202{bad}\uE201',
    ...["https://example.com/a.html", "relative.html", "/tmp/a.js", "/tmp/a\n.html"].map(path => `\uE200visualize\uE202${JSON.stringify({ path })}\uE201`),
    '`\uE200visualize\uE202{"path":"/tmp/a.html"}\uE201`',
    'Example: \uE200visualize\uE202{"path":"/tmp/a.html"}\uE201',
  ]) assert.equal(visualizationReference(text), null);
});

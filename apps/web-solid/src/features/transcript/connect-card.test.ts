import { test } from "node:test";
import assert from "node:assert/strict";
import { parseConnectCard } from "./connect-card";

test("reads connection cards emitted by the agent, including escaped text", () => {
  assert.deepEqual(parseConnectCard('root = Connect("custom-123", "Read \\"reports\\"", true)'), { plugin: "custom-123", reason: 'Read "reports"', reconnect: true });
  assert.deepEqual(parseConnectCard('root = Connect("tools")'), {plugin: "tools", reconnect: false});
  assert.deepEqual(parseConnectCard('root = Connect("tools", null, true)'), {plugin: "tools", reconnect: true});
});

test("rejects other expressions and malformed cards without executing anything", () => {
  for (const spec of ['root = Connect("tools"); alert(1)', 'root = Connect(code())', 'other = Connect("tools")', 'root = Connect("")', 'root = Connect("tools", 42)', 'root = Connect("tools", "' + 'x'.repeat(301) + '")', 'root = Connect("bad\\q")']) assert.equal(parseConnectCard(spec), null);
});

import { test } from "node:test";
import assert from "node:assert/strict";
import type { MessagePart, SessionMessageEntry } from "@/core/protocol";
import { activityLabel, zapperActivity } from "./turn-activity";

const streaming = (...parts: MessagePart[]): SessionMessageEntry => ({
  id: "reply", role: "assistant", deviceId: "local", createdAt: 0, status: "streaming", parts,
});
const tool = (kind: string, resolved = false): MessagePart => ({
  id: kind, kind: "tool", call: { kind, name: kind }, resolved,
});

test("maps real tools without inferring events from arbitrary tool names", () => {
  const pairs = {
    readFile: "read", writeFile: "write", editFile: "edit", applyPatch: "edit", glob: "search",
    search: "search", exec: "command", webFetch: "fetch", webSearch: "webSearch", unknown: "other",
  };
  for (const [kind, activity] of Object.entries(pairs)) {
    assert.equal(zapperActivity(streaming(tool(kind))), activity);
    assert.equal(zapperActivity(streaming(tool(kind, true))), "thinking");
  }
  assert.equal(zapperActivity(streaming(tool("search"), tool("readFile", true))), "search");
  assert.equal(zapperActivity(streaming({ kind: "tool", id: "agent", call: { kind: "unknown", name: "Agent: Review" } })), "delegate");
  assert.equal(zapperActivity(streaming({ kind: "uiBlock", id: "block", spec: "" })), "build");
  assert.equal(activityLabel("wait", 2), "Waiting for 2 agents");
});

test("appended text supersedes earlier tools, not later events or settled replies", () => {
  const text = { kind: "text", id: "t", text: "" } as const;
  const entry = streaming(tool("search"), { ...text });
  assert.equal(zapperActivity(entry), "search");
  entry.parts[1] = { ...text, text: "I" };
  assert.equal(zapperActivity(entry), "stream");
  assert.equal(activityLabel(zapperActivity(entry), 0), "Writing");
  assert.equal(zapperActivity({ ...entry, status: "complete" }), "thinking");
  assert.equal(zapperActivity({ ...entry, status: "aborted" }), "thinking");
  entry.parts.push(tool("readFile"));
  assert.equal(zapperActivity(entry), "read");
  entry.parts.push({ kind: "reasoning", id: "r", text: "consider" });
  assert.equal(zapperActivity(entry), "thinking");
});

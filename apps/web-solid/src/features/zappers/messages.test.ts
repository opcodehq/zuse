import assert from "node:assert/strict";
import { test } from "node:test";
import type { SessionMessageEntry } from "@/core/protocol";
import { attribution, isEnvelopeTitle, isIntroduction, reactionReply, zapperMessage } from "./messages";

const sender = { zapperId: "z", chatId: "c", name: "Release" };
const entry = (over: Partial<SessionMessageEntry> & { source?: unknown; text?: string }): SessionMessageEntry => {
  const { source, text = "", ...rest } = over;
  return { id: "m", role: "user", deviceId: "d", createdAt: 0, status: "complete", parts: [{ kind: "text", id: "t", text }, ...(source ? [{ kind: "messageSource", id: "source", source }] : [])], ...rest } as unknown as SessionMessageEntry;
};

test("reads both names of the envelope and drops the execution context", () => {
  assert.deepEqual(zapperMessage(`[Message from Zapper ${JSON.stringify(sender)}]\n\nHi\n\n[Zapper execution context]\nsecret`), { sender, text: "Hi" });
  assert.deepEqual(zapperMessage(`[Message from Zot {"zotId":"z","chatId":"c","name":"Release"}]\n\nHi\n\n[Zot execution context]\nsecret`), { sender, text: "Hi" });
  assert.equal(zapperMessage("[Message from Zapper {}]\n\nHi"), null);
  assert.equal(zapperMessage("[Message from Zapper nope"), null);
  assert.equal(isEnvelopeTitle("[Message from Zot {"), true);
});

test("shows the source's words, never the assembled prompt", () => {
  const update = entry({ text: "brief", source: { _tag: "zapper", text: "2 threads finished", sender } });
  assert.deepEqual(attribution(update, "brief"), { text: "2 threads finished", sender, label: null });
  assert.equal(attribution(entry({ text: "brief", source: { _tag: "zapper", text: "Hello", sender, typed: true } }), "brief")!.sender, null);
  assert.equal(attribution(entry({ source: { _tag: "slack", text: "x", author: "Ada", channel: "eng" } }), "")!.label, "Ada in #eng · Slack");
  assert.equal(attribution(entry({ source: { _tag: "github", text: "x", repository: "a/b", number: 4 } }), "")!.label, "a/b#4 · GitHub");
  assert.equal(attribution(entry({ text: "plain" }), "plain"), null);
});

test("hides only the engine's own introduction prompt", () => {
  const source = { _tag: "zapper", text: "x", sender };
  assert.equal(isIntroduction(entry({ id: "zapper-introduction-z", source })), true);
  assert.equal(isIntroduction(entry({ id: "zapper-introduction-z", source: { ...source, typed: true } })), false);
  assert.equal(isIntroduction(entry({ id: "zapper-introduction-z" })), false);
  assert.equal(isIntroduction(entry({ source })), false);
});

test("a lone emoji answers the person's message", () => {
  const reply = entry({ role: "assistant", text: " 👍 " });
  assert.equal(reactionReply(reply, entry({ text: "Ship it" })), "👍");
  assert.equal(reactionReply(reply, entry({ source: { _tag: "zapper", text: "update", sender } })), null);
  assert.equal(reactionReply(entry({ role: "assistant", text: "👍 done" }), entry({})), null);
  assert.equal(reactionReply({ ...reply, status: "streaming" } as SessionMessageEntry, entry({})), null);
  assert.equal(reactionReply(reply, undefined), null);
});

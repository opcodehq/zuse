import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import type { SessionMessageEntry } from "@/core/protocol";
import { attribution, isEnvelopeTitle, isIntroduction, reactionReply, internMessage } from "./messages";

const sender = { internId: "z", chatId: "c", name: "Release" };
const entry = (over: Partial<SessionMessageEntry> & { source?: unknown; text?: string }): SessionMessageEntry => {
  const { source, text = "", ...rest } = over;
  return { id: "m", role: "user", deviceId: "d", createdAt: 0, status: "complete", parts: [{ kind: "text", id: "t", text }, ...(source ? [{ kind: "messageSource", id: "source", source }] : [])], ...rest } as unknown as SessionMessageEntry;
};

test("reads both names of the envelope and drops the execution context", () => {
  assert.deepEqual(internMessage(`[Message from Intern ${JSON.stringify(sender)}]\n\nHi\n\n[Intern execution context]\nsecret`), { sender, text: "Hi" });
  assert.deepEqual(internMessage(`[Message from Zot {"zotId":"z","chatId":"c","name":"Release"}]\n\nHi\n\n[Zot execution context]\nsecret`), { sender, text: "Hi" });
  assert.equal(internMessage("[Message from Intern {}]\n\nHi"), null);
  assert.equal(internMessage("[Message from Intern nope"), null);
  assert.equal(isEnvelopeTitle("[Message from Zot {"), true);
  assert.equal(isEnvelopeTitle("[Message from Zuse chat Release (c-9). Rep"), true);
});

test("shows the source's words, never the assembled prompt", () => {
  const update = entry({ text: "brief", source: { _tag: "intern", text: "2 threads finished", sender } });
  assert.deepEqual(attribution(update, "brief"), { text: "2 threads finished", sender, label: null });
  assert.equal(attribution(entry({ text: "brief", source: { _tag: "intern", text: "Hello", sender, typed: true } }), "brief")!.sender, null);
  assert.equal(attribution(entry({ source: { _tag: "slack", text: "x", author: "Ada", channel: "eng" } }), "")!.label, "Ada in #eng · Slack");
  assert.equal(attribution(entry({ source: { _tag: "github", text: "x", repository: "a/b", number: 4 } }), "")!.label, "a/b#4 · GitHub");
  assert.equal(attribution(entry({ text: "plain" }), "plain"), null);
});

test("hides only the engine's own introduction prompt", () => {
  const source = { _tag: "intern", text: "x", sender };
  assert.equal(isIntroduction(entry({ id: "intern-introduction-z", source })), true);
  assert.equal(isIntroduction(entry({ id: "intern-introduction-z", source: { ...source, typed: true } })), false);
  assert.equal(isIntroduction(entry({ id: "intern-introduction-z" })), false);
  assert.equal(isIntroduction(entry({ source })), false);
});

test("a lone emoji answers the person's message", () => {
  const reply = entry({ role: "assistant", text: " 👍 " });
  assert.equal(reactionReply(reply, entry({ text: "Ship it" })), "👍");
  assert.equal(reactionReply(reply, entry({ source: { _tag: "intern", text: "update", sender } })), null);
  assert.equal(reactionReply(entry({ role: "assistant", text: "👍 done" }), entry({})), null);
  assert.equal(reactionReply({ ...reply, status: "streaming" } as SessionMessageEntry, entry({})), null);
  assert.equal(reactionReply(reply, undefined), null);
});

test("reads messages saved before Zappers were renamed Interns", () => {
  const text = '[Message from Zapper {"zapperId":"z","chatId":"c","name":"Bruno"}]\n\nhi\n\n[Zapper execution context]\nbrief';
  assert.deepEqual(internMessage(text), { sender: { internId: "z", chatId: "c", name: "Bruno" }, text: "hi" });
});

const headers: Record<string, { text: string; shown: { name: string; text: string; report?: string } | null }> =
  JSON.parse(readFileSync(new URL("../../../../../crates/protocol/fixtures/messages/sender-headers.json", import.meta.url), "utf8"));
for (const [name, { text, shown }] of Object.entries(headers).filter(([key]) => !key.startsWith("_")))
  // An activity notice's one line (`report`) is not drawn on the web: it shows the notice itself, under its sender.
  test(`names a message's sender as every app does: ${name}`, () => {
    const read = internMessage(text);
    assert.deepEqual(read && { name: read.sender.name, text: read.text, activity: !!read.sender.activity }, shown && { name: shown.name, text: shown.text, activity: !!shown.report });
  });

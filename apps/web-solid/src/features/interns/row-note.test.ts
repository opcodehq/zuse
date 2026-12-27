import assert from "node:assert/strict";
import { test } from "node:test";
import { rowNote } from "./row-note";

const intern = (over: object = {}) => ({ status: "active", decisions: [], issues: [], ...over }) as unknown as Parameters<typeof rowNote>[0];
const ask = { id: "d", workerChatId: null, question: "Ship?", answer: null };

test("a quiet Intern has no line under its name", () => {
  assert.equal(rowNote(intern(), "awake"), null);
  assert.equal(rowNote(intern(), "resting"), null);
  assert.equal(rowNote(intern({ decisions: [{ ...ask, answer: "Yes" }] }), "done"), null);
});
test("its status comes first, then what waits, then what it is doing", () => {
  assert.equal(rowNote(intern({ status: "paused", decisions: [ask] }), "working"), "Paused");
  assert.equal(rowNote(intern({ decisions: [ask] }), "working"), "1 thing waiting for you");
  assert.equal(rowNote(intern({ decisions: [ask], issues: [{ details: { status: "needsYou" } }] }), "working"), "2 things waiting for you");
  assert.equal(rowNote(intern(), "working"), "Working");
  assert.equal(rowNote(intern(), "offline"), "Offline");
});

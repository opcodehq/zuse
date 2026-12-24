import assert from "node:assert/strict";
import { test } from "node:test";
import { frameChat } from "./task-frame";

test("a cloud chat's frame opens on the conversation's session, not on the workspace's chat id", () => {
  assert.equal(frameChat({ chatId: "chat_c1", initialSessionId: "s_1" }), "s_1");
  // Until the session is known the frame opens on no chat, rather than on one its computer has never heard of.
  assert.equal(frameChat({ chatId: "chat_c1", initialSessionId: "" }), null);
  assert.equal(frameChat(null), null);
});

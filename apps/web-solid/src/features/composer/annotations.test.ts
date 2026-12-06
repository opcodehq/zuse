import { test } from "node:test";
import assert from "node:assert/strict";
import { annotationPrompt } from "./annotations";

test("annotations precede prompt text in the message sent to the agent", () => {
  const annotations = [{ id: "a", entryId: "reply-1", quote: "First line\nSecond line", note: "Please check this" }];
  assert.equal(annotationPrompt(annotations), "> First line\n> Second line\n\nPlease check this");
  assert.equal(annotationPrompt(), "");
});

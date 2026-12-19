import assert from "node:assert/strict";
import test from "node:test";
import { clearDismissedPromptSuggestions, dismissPromptSuggestion, resolvePromptSuggestion } from "./promptSuggestion";

const idleSession = {
  chatId: "c1",
  status: "idle" as const,
  lastCompletedTurn: "t1",
  promptSuggestion: { turnId: "t1", text: "Run the test suite" },
};

test("offers suggestion for idle chat matching latest completed turn", () => {
  clearDismissedPromptSuggestions();
  const result = resolvePromptSuggestion({
    enabled: true,
    suppressed: false,
    chatId: "c1",
    session: idleSession,
    draftText: "",
    hasAttachments: false,
    hasAnnotations: false,
  });
  assert.deepEqual(result, { chatId: "c1", turnId: "t1", text: "Run the test suite" });
});

test("hides suggestion when draft has text, disabled, working, or stale turn", () => {
  clearDismissedPromptSuggestions();
  assert.equal(
    resolvePromptSuggestion({
      enabled: false,
      suppressed: false,
      chatId: "c1",
      session: idleSession,
      draftText: "",
      hasAttachments: false,
      hasAnnotations: false,
    }),
    null,
  );
  assert.equal(
    resolvePromptSuggestion({
      enabled: true,
      suppressed: false,
      chatId: "c1",
      session: idleSession,
      draftText: "hello",
      hasAttachments: false,
      hasAnnotations: false,
    }),
    null,
  );
  assert.equal(
    resolvePromptSuggestion({
      enabled: true,
      suppressed: false,
      chatId: "c1",
      session: { ...idleSession, status: "working" },
      draftText: "",
      hasAttachments: false,
      hasAnnotations: false,
    }),
    null,
  );
  assert.equal(
    resolvePromptSuggestion({
      enabled: true,
      suppressed: false,
      chatId: "c1",
      session: { ...idleSession, lastCompletedTurn: "t2" },
      draftText: "",
      hasAttachments: false,
      hasAnnotations: false,
    }),
    null,
  );
});

test("dismissing a turn hides only that turn's suggestion", () => {
  clearDismissedPromptSuggestions();
  dismissPromptSuggestion("c1", "t1");
  assert.equal(
    resolvePromptSuggestion({
      enabled: true,
      suppressed: false,
      chatId: "c1",
      session: idleSession,
      draftText: "",
      hasAttachments: false,
      hasAnnotations: false,
    }),
    null,
  );
  assert.deepEqual(
    resolvePromptSuggestion({
      enabled: true,
      suppressed: false,
      chatId: "c1",
      session: { ...idleSession, lastCompletedTurn: "t2", promptSuggestion: { turnId: "t2", text: "Ship it" } },
      draftText: "",
      hasAttachments: false,
      hasAnnotations: false,
    }),
    { chatId: "c1", turnId: "t2", text: "Ship it" },
  );
});

import assert from "node:assert/strict";
import test from "node:test";
import { classifyError, classifyFailure, failureClass, failureWording, providerErrorMessage } from "./failureClass";

test("a failed credit turn offers Retry instead of looking like a reconnect", () => {
  const message = "Zuse credits are temporarily unavailable. Try again shortly.";
  assert.equal(classifyError(message), "generic");
  assert.equal(classifyFailure(message), "model_capacity");
  assert.equal(classifyFailure("Model request failed (managed_inference_http_503)."), "model_capacity");
  assert.equal(classifyFailure("Zuse credits could not be reached from this computer. Send the message again in a moment."), "network");
  assert.equal(classifyError("Connection lost, retrying"), "reconnecting");
});

test("errors read as the same classes as desktop", () => {
  for (const [text, expected] of [
    ["API Error: 529 {\"type\":\"overloaded_error\"}", "model_capacity"],
    ["401 Unauthorized: invalid x-api-key", "auth_failed"],
    ["Codex stopped responding, so this turn was ended.", "stalled"],
    ["codex app-server exited with exit status: 1", "harness_crash"],
    ["request timed out after 60s", "timeout"],
    ["error sending request: dns error: failed to lookup address", "network"],
    ["The 'x' model is not supported when using Codex with a ChatGPT account", "cli_model_unsupported"],
    ["something odd", "unknown"],
  ] as const) assert.equal(classifyFailure(text), expected, text);
  assert.match(providerErrorMessage("unsupported_model"), /newer Codex/);
});

test("server records name a class; unknown keeps the generic wording", () => {
  assert.equal(failureWording(failureClass("runtime_lost"))?.title, "Computer lost this turn");
  // A first message that never started (ROLL-11, ROLL-12) offers Retry.
  assert.equal(failureWording(failureClass("not_started"))?.title, "Agent didn't start");
  // A person's Stop ended it before the agent read it: nothing failed.
  assert.deepEqual(failureWording(failureClass("stopped")), { title: "Message stopped", next: "It was stopped before the agent read it. Retry to send it again." });
  assert.equal(failureWording(failureClass("unknown")), null);
  assert.equal(failureClass("toString"), null);
  assert.equal(failureClass(undefined), null);
});

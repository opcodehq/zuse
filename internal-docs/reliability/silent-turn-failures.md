# Silent turn failures: a turn that never starts reads as "working" forever

A turn can fail before the agent produces anything (the harness refuses the
model, the run never starts). When that happens on a cloud computer the user
gets no error, the chat shows the turn as running, and anything they send next
waits behind a turn that will never end.

## Symptom (what the user saw)

- A new cloud chat: the message is sent, the chat shows the agent working, and
  nothing ever arrives. No error, no retry button. (2026-12-17, staging.)
- A second message in that chat is never delivered: the desktop holds it
  behind the first turn, which it still shows as running. (2026-12-17,
  staging, gate probe.)
- A new cloud Intern never introduces itself; its coordinator chat stays
  empty. (2026-12-17, staging, gate flow 1.)
- An Intern on a credit model is sent an image: nothing comes back, and every
  message after it in that chat fails the same way, with no error shown.
  (2026-12-22, staging, release gate; ZUSE-303.)

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-12-17 | none yet; found by gate flows 1, 2 and 3 on staging | From about 09:10Z every new cloud computer's first turn on `chatgpt/gpt-6.1-sol` (Zuse native harness, paid by the Codex connection) failed on the computer with "This model is unavailable. Choose a model from the current catalog." (`zuse_engine::sessions` WARN `run failed to start`). The same pick passed at 08:00Z. A/B on staging ruled out the server build (bc63c03d and the #1046 combo both fail) and the runtime registration (5aa5fabc current with nothing pending also fails). The server recorded the `launch:` command as `outcome-unknown` / `unknown`; the desktop showed lifecycle Running with no error; a second message 150 s later never reached the server. In a launched Intern the failed run left entries in the coordinator chat, so the introduction was skipped and the Intern never spoke. | Open. Cause outside the deploys (the live model list the native harness reads for the Codex connection, or the connection itself) is under investigation. Fix shape below. |
| 2026-12-22 | `swarajbachu/managed-models-never-fail-on-images` (on #1231); ZUSE-303 investigation; gate runs 51011199625 and 51019633513 | On Interns using credit models (`managed/kimi-k2.6` and the rest), an image message failed and so did every later message of that conversation: the gate saw the execution rows `failed` / `unknown` for the image message and for each one after it. `ManagedModels::credential` built every credit route with `images: false`; the request builder (`harness/src/transport/request.rs`) refused any history holding an image on such a route with `unsupported_images`; the runtime inlines attachments into the user message, which stays in the durable history, so every later request carried it and failed too. The code matched no failure class, so the app showed nothing. | The request builder replaces each image (inline or in a tool result) with a one-line note naming the model and the saved path, so the request succeeds and the agent tells the user it couldn't see it. Credit models carry an `images` flag from the server catalog (off unless the operator marks the model; the server then accepts data-URL images for it only). `unsupported_*` refusals classify as `unsupported_input` ("This model can't do that"), never `unknown`. |

## Root causes

1. **A run that fails to start leaves no terminal state the user can see.**
   The engine logs a warning; the turn is neither ended with an error entry
   nor marked failed in a way the desktop renders.
2. **The desktop's "busy" comes from the turn's lifecycle, not its outcome.**
   With no terminal event it stays Running, and later messages queue behind
   it.
3. **The model check has no second chance.** The native harness looks the
   model up once in its inventory (`NativeHarness::options`, cached
   `inventory(false)`) and fails the turn on a miss, so a list that is briefly
   incomplete fails the turn for good.
4. **The server treats a first turn that ends `outcome-unknown` as nothing.**
   It is not turned into a failed message the user can retry.
5. **A capability refusal in the request builder is permanent for the chat.**
   Anything checked against the whole history (images) fails every later turn
   once it is in the history, and its code (`unsupported_images`) had no
   failure class, so it read as `unknown` (ZUSE-303).

## Fixes that worked / fixes that didn't

None yet. Fix shape (owned by a separate PR, not #1046):

- (a) Engine: a run that fails to start ends its turn with a visible error
  entry and a terminal lifecycle, on local and cloud alike.
- (b) Native harness: on a model miss, refresh the inventory once
  (`inventory(true)`) before failing.
- (c) Server: a `launch:` (or any) command that ends `outcome-unknown` is
  shown as a failed message with a retry.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| SILENT-1 | A turn whose run fails to start ends with an error the user sees, and the chat stops showing it as working. | `crates/engine/tests/e2e.rs` `start_failure_lands_in_the_transcript` (the error entry, and `failed` / `not_started` so nothing holds the chat); `crates/ui/src/composer/tray.rs` `a_cloud_turn_that_ends_errored_shows_its_error_with_retry`; `crates/ui/src/shell/cloud_conversation.rs` `a_failed_run_settles_its_message_without_a_reply` (#1047) | ADDED |
| SILENT-2 | A model missing from a stale inventory is looked up again before the turn fails. | `crates/engine/src/native_harness/tests.rs` `a_model_missing_from_the_cached_inventory_is_read_again_once`, `a_model_that_stays_missing_refuses_the_turn_as_not_started` (#1047) | ADDED |
| SILENT-3 | An image never fails a turn, or the turns after it, on a model that can't view images: it reaches the model as a note; a model marked as viewing images still gets it. | `crates/harness/src/transport/tests.rs` `images_reach_a_route_without_vision_as_a_note_not_a_failure` (all four protocols); `crates/engine/src/harness_models/tests.rs` `an_image_never_fails_a_credit_model_turn_or_the_turns_after_it`; `crates/cloud/src/inference/tests.rs` `inline_images_are_accepted_only_for_a_model_that_views_them` | ADDED |
| SILENT-4 | A turn the model refuses for a capability (`unsupported_images`, `unsupported_tools`, `unsupported_reasoning`) has a readable class, never `unknown`. | `crates/protocol/src/failure_class.rs` `unsupported_model_input_has_a_readable_class` | ADDED |

## Before you touch turn start, harness model lookup or cloud admission, read this

- Every way a turn can fail before the agent speaks must end in a state the
  desktop renders as finished with an error. A log line is not a state.
- Never let one failed turn block the next message in the same chat.
- Never refuse a request for something in the history. What a model can't
  take is replaced in the outgoing request, in the request builder, so one
  message can't fail every later turn.
- Gate flows 1 to 3 catch this only as a timeout; read the computer's
  `rust-runtime.log` for `run failed to start` when they time out.

## Related

- [base-runtime-rollouts.md](base-runtime-rollouts.md): the 2026-12-15
  occurrence had the same first-turn message, caused by a base and runtime
  mismatch; follow-ups worked there.
- [verification-gaps.md](verification-gaps.md): the gate found this; scripts
  did not.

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
- A new team Intern on a credit model starts its kickoff: the first transcript
  entries appear, then nothing for about seven minutes. No question, no
  error, no end of turn; it moved again only when the next message arrived.
  (2026-12-22, staging, gate run 51059637385 flow 11.)

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-12-17 | none yet; found by gate flows 1, 2 and 3 on staging | From about 09:10Z every new cloud computer's first turn on `chatgpt/gpt-6.1-sol` (Zuse native harness, paid by the Codex connection) failed on the computer with "This model is unavailable. Choose a model from the current catalog." (`zuse_engine::sessions` WARN `run failed to start`). The same pick passed at 08:00Z. A/B on staging ruled out the server build (bc63c03d and the #1046 combo both fail) and the runtime registration (5aa5fabc current with nothing pending also fails). The server recorded the `launch:` command as `outcome-unknown` / `unknown`; the desktop showed lifecycle Running with no error; a second message 150 s later never reached the server. In a launched Intern the failed run left entries in the coordinator chat, so the introduction was skipped and the Intern never spoke. | Open. Cause outside the deploys (the live model list the native harness reads for the Codex connection, or the connection itself) is under investigation. Fix shape below. |
| 2026-12-22 | `swarajbachu/managed-models-never-fail-on-images` (on #1231); ZUSE-303 investigation; gate runs 51011199625 and 51019633513 | On Interns using credit models (`managed/kimi-k2.6` and the rest), an image message failed and so did every later message of that conversation: the gate saw the execution rows `failed` / `unknown` for the image message and for each one after it. `ManagedModels::credential` built every credit route with `images: false`; the request builder (`harness/src/transport/request.rs`) refused any history holding an image on such a route with `unsupported_images`; the runtime inlines attachments into the user message, which stays in the durable history, so every later request carried it and failed too. The code matched no failure class, so the app showed nothing. | The request builder replaces each image (inline or in a tool result) with a one-line note naming the model and the saved path, so the request succeeds and the agent tells the user it couldn't see it. Credit models carry an `images` flag from the server catalog (off unless the operator marks the model; the server then accepts data-URL images for it only). `unsupported_*` refusals classify as `unsupported_input` ("This model can't do that"), never `unknown`. |
| 2026-12-22 | `swarajbachu/model-stalls-retry-then-show` (on #1232 / #1218); gate run 51059637385 flow 11 attempt 1 | A new team Intern on `managed/kimi-k2.6` published its first transcript entries and then produced nothing for about seven minutes; the server logged no warning, the computer's logs were gone. Reading the managed path end to end: the per-chunk stream timer (120 s) reset on any bytes, and our inference proxy forwards upstream SSE bytes verbatim, comments included (`crates/cloud/src/inference/stream.rs` `push`). An upstream that queues the request and sends keepalive comments, or lifecycle events such as `response.created` / `response.in_progress`, kept the stream "alive" on the computer (and kept the server's own 120 s read-idle from firing, so it logged nothing) until the server's 15-minute stream deadline. Secondary: a stall that did time out (`model_headers_timeout`, 120 s) was retried twice, so three stalls in a row were six silent minutes; admission, the request budget and the inference token waits had no bound of their own. | Progress-based watchdog in the transport: the stream inactivity clock moves only on model events (text, reasoning, tool calls, output items, completion), never on keepalives, comments, pings or lifecycle events. Bounds: headers 90 s; first model event within 90 s of headers (150 s with reasoning asked for); none for 120 s mid-stream (150 s with reasoning); 120 s of no bytes at all. Admission, budget and token waits are bounded at 30 s. A stall before anything visible is asked once more (`STALL_RETRIES`), in the broker and the managed loop alike; a second stall ends the turn with "The model stopped responding. Try again." (class `stalled`). Nothing is replayed after visible text. |
| 2026-12-22 | none yet; found by fast flow 19 (ZUSE-308) on the local stack | A credit model whose upstream answers 502 fails the turn at once with "Model request failed (managed_inference_provider_stream_error)", although the harness means to retry 502, 503 and 504. The server turns the status into `inference_upstream_failed` (`crates/cloud/src/inference/mod.rs`), which `provider_error` (`crates/harness/src/transport/stream.rs`) does not know and so treats as final. | Not fixed. It may be deliberate, since the upstream could have billed the request: decide that first. See SILENT-7. |
| 2026-12-24 | #1276, `swarajbachu/unrun-message-stays-in-chat`; found by `rust_cloud_guest_mailbox_accepts_before_start_and_recovers_lost_ack_and_receipt` failing once and passing on retry | The computer accepted a message and died before the turn took it from its queue. The next start rightly did not run it (it cannot know whether it ran), but nothing wrote it to the chat either: only the server's record showed it, and that goes once the message is reviewed, which sending another message does by itself. Forced by holding the queue 0.7 s: lost 10 of 10. | Every path that ends an accepted message without running it writes its row first (`keep_unrun_message`). It is still not run again: the person sees it and can send it again. |
| 2026-12-24 | `swarajbachu/read-the-reply-before-the-exit`; found by `access_mode_rejection_stops_before_sending_the_prompt` failing once and passing on retry | An agent refused a setup step (its access mode, a sign-in, opening the session) and exited at once. The app sometimes showed "agent exited during setup" in place of the agent's reason: the reply and the exit were both waiting, and the engine picked one at random. | When an agent's output ends, the engine takes the outcome already decided for the request: the reply, if one was read, or that the agent exited without one. |
| 2026-12-24 | `swarajbachu/working-before-joining-message`; found by a test of the engine failing under load | A message was given to an agent that was already running, and the chat was set to "working" only after that. If the agent asked a question at once, "working" replaced "waiting for you": the row showed no question, and a shutdown cancelled the turn instead of keeping the question. | "Working" is said first, for every agent (SILENT-10). |
| 2026-12-24 | `swarajbachu/chat-goes-on-after-a-cut-off-tool`; seen in the real app on staging, present since at least 0.28.0 | A command, file edit or wait of our built-in agent was cut off by a person's Stop, a computer going to sleep, or a crash. Every later message to that chat then failed within 2 seconds with "Tool wait_process has an unknown outcome. Inspect it before retrying.", for good. The call stayed saved as started, and each new turn refused to go past it; an existing test asserted that. | The next turn records one result for the call: it was cut off, may or may not have taken effect, check before repeating it. Calls waiting behind it are answered as not run. The agent decides; nothing runs twice, and chats already stuck recover on their next message. Accepted: a stuck chat that is messaged while its computer sleeps fails once more on the old software, before the computer updates itself (3 of 3 times on staging). |
| 2026-12-24 | `swarajbachu/waiting-messages-run-after-a-failed-turn`; seen in the real app on staging | Several messages were sent while the first was worked on. The model stopped responding twice, so the first turn and the next ended failed. The other messages stayed "taken, never started" for good, and any later message waited behind them. Our built-in agent keeps a message it was given in its saved mailbox. After the failure the engine rightly sent the waiting messages again, but the next turn had already read all of them from that mailbox and told nobody. To each one sent again the agent answered "I have it"; the engine then dropped it without saying what became of it. | A runtime that ends with a failed turn gives back what it never read. A message an agent says it has, without a place of its own in the reply, belongs to the running turn and ends with it. Waiting messages are kept in one list per chat and handed over in order; anything sent meanwhile goes behind them, and one that can't be handed over is reported as not run (SILENT-12). |
| 2026-12-24 | same branch; seen in the real app on staging | A message was sent into a running turn and stopped 0.8 seconds later. The server recorded it as stopped, with Retry. The computer had it on its way into the turn, and started it a second later. The computer went by what had got there first: it ended what a turn had when the Stop acted, and nothing that came to the turn, or after it, a moment later. | A message is ended by a Stop that the server put behind it, whichever gets to the computer first (SILENT-13). |
| 2026-12-24 | `swarajbachu/codex-question-card`; seen in the real app on staging | A new Cloud Intern on Codex asked its first question as plain text; nothing could be clicked. When it had been told to wait for the answer, "Writing a reply" stayed while Codex slept and woke for minutes, each time with a new model request (about 16,000 input tokens a minute). Codex 0.177.3 asks with another tool than 0.166.0: it doesn't wait. The question is a message item with a `questions` field, and the next input is the reply. Our adapter knew only the tool that waits. | The adapter shows such a question through the same input bridge as every other one, and keeps the run open until it is answered, whatever Codex's own turn does (SILENT-14). Chats that already hold such a question as plain text need nothing: a normal message answers it. |
| 2026-12-24 | `swarajbachu/finished-without-words`; seen in the real app on staging, 3 of 3 rounds in everyday words ("Start two threads ... tell me only when both are done"); 0.29.4 has the same check | The opposite of silence: finished work shown as failed. Our built-in agent did its work and ended without writing, or read a thread's report and had nothing to add. The turn went red with "Model request failed (empty_model_response)", the Intern got "Needs attention", and Retry started the same threads a second time. Any response without text and without a tool call was an error; one exception let an Intern's acknowledgement pass. A worker thread on the same computer that ended without writing had its earlier result reported to its Intern as a new one. | One rule in place of the exception: a properly finished empty response is asked once more, and then ends the turn well if there was work since the last message, or if the turn only read a report. A person's message that got neither work nor words still fails (SILENT-15). A thread's report has only what was written in the turn it is about. |
| 2026-12-24 | same branch; seen in the real app on staging, 3 of 3; 0.29.4 has the same loop | Three messages sent while a reply ran ("capital of France", "of Spain", "of Italy") all joined the turn and were recorded as finished, but the built-in agent answered only the last. The model was given them in a row and asked once, and nothing told it that each one waits. An Intern dealt with all of them: each message it is sent while it works comes under a heading that says to act on it. | One sentence in the standing instructions, for coding agents and Interns, and added once to chats that began without it (SILENT-16). |
| 2026-12-24 | `swarajbachu/stopped-work-stays-stopped`; real app on staging, d8a5fc620: 7 of 11 new chats with the built-in agent (stopped in the middle of the text 3 of 3) | A request was stopped and a different one sent: the agent first did the stopped work, then the new one. A Stop saved nothing, so the conversation had two messages of the person in a row and no word about the Stop, and SILENT-16 asks for each of them. Agents the turn had started were started again too. | When somebody stops a turn, its saved conversation says so behind all it has: what was unfinished is called off unless it is asked for again. A Retry says the message again, behind the note (SILENT-17). |
| 2026-12-25 | `swarajbachu/a-slow-reader-ends-no-turn`; seen once in the real app on staging | A long reply of the built-in agent ended after 13 seconds with "The native event buffer filled", class `unknown`. Two short messages had joined the turn in the last five seconds. Between the agent and the chat stood a queue of 256 pieces, and a full queue stopped the turn. Joining made the reader stop: with every message it asked the server for the sign-ins and the model list again, and read nothing until the answer came. That this was the delay in the seen case is read from the code, not measured there. A second queue behind it dropped the end of a stopped turn when it was full. | Neither queue has a limit, and a message that joins a turn for the same model asks the server nothing (SILENT-18). |
| 2026-12-27 | `swarajbachu/restarted-turns-say-so`; the owner's chat in production, reference 4XWEZ77Q | A package install restarted a computer's runtime under a working agent (KILL-14). The chat said "The turn failed. It started and then stopped." and nothing about the restart. A runtime that is told to stop ends its agents first, and an agent ended this way reports an error. Its text named no known reason, so the turn was recorded as `failed` / `unknown`. A killed runtime was already recorded as lost. | While the runtime stops, a turn that ends in any way but done, and that nobody had stopped, is recorded as lost with its computer (`runtime_lost`): the chat says the computer restarted, with Retry (SILENT-19). |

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
6. **A stream counted bytes, not model progress.** Any bytes reset the
   inactivity timer, so keepalive comments and lifecycle events from an
   upstream that is queuing (forwarded verbatim by our proxy) held a turn
   open with nothing on screen, and timed-out stalls were retried twice at
   120 s each.
7. **A message's chat row was written only by the turn that ran it.** An
   accepted message that never got a turn had no row, so ending it as unknown
   left the person's own words out of their chat.
8. **"I have it" was taken for an end.** The engine forgot a message on the
   agent's receipt, though only a boundary or a turn's end says what became
   of it. Three other ways out of a run (no start, and the two retries after a
   crash) dropped the messages waiting in it, two hand-overs at once could
   swap their order, and a run the engine replaced counted as stopped by a
   person, so what it had not read was cancelled. A Stop looked only at the
   run, not at what waited for the next one; and on a cloud computer a message
   sent while the stopped run was still ending went into a queue that nothing
   empties there.
   A message for a run that had just ended could stop the next run, which was
   another message's.
9. **A Stop was taken for a crash.** The run loop looks for a Stop, then at the
   agent's stream. A Stop between the two, answered at once by an agent that
   closed its stream, read as a crash; on a person's own computer the engine
   then ran the stopped message again.
10. **A Stop went by when things reached the run.** Between the server and the
    agent a message passes several hands. A Stop ended only what was in some of
    them at that moment, so a message still in another one started afterwards.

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
| SILENT-5 | A model stream stays alive only while the model makes progress: keepalives, comments, pings and lifecycle events never reset the inactivity clock, and every wait on the model path (admission, budget, token, headers, first event, mid-stream) has a bound. | `crates/harness/src/transport/stall_tests.rs` `keepalives_never_count_as_model_progress`, `lifecycle_and_ping_events_are_not_progress`, `slow_reasoning_with_progress_never_times_out` | ADDED |
| SILENT-6 | A model that stalls before anything is shown is asked once more; a second stall ends the turn with "The model stopped responding. Try again." (class `stalled`), never silence; nothing is replayed after visible text. | `crates/harness/src/transport/stall_tests.rs` `a_keepalive_only_stream_stalls_and_is_asked_again`, `a_request_that_hangs_before_headers_is_asked_again_and_succeeds`, `two_stalls_end_the_request_with_a_visible_failure`, `a_stall_after_visible_text_is_never_replayed`; `crates/engine/src/harness_models/tests.rs` `a_managed_stream_of_keepalives_stalls_and_is_asked_again`, `a_managed_model_that_stalls_twice_fails_visibly`; `crates/protocol/src/failure_class.rs` `a_stalled_model_request_reads_as_stalled`; `crates/harness/tests/broker.rs` `transient_errors_have_bounded_budgeted_retries` | ADDED |
| SILENT-7 | A gateway status (502, 503, 504) from a credit model's upstream before any output is retried like the same status from a direct provider, or this ledger says why it must not be. | MISSING. Reproduce on the local stack with `python3 scripts/acceptance/team-live/flows.py fault model unavailable`. Flow 19 covers only the retryable stream error `server_error`. | MISSING |
| SILENT-8 | A message the computer accepted is in its chat, exactly once, also when the computer dies before its turn starts, or the turn is cancelled or refused before it runs. | `crates/cloud-runtime/src/task_progress.rs` `cold_admission_is_quarantined_before_preparation_gate_can_open`; `crates/cloud/tests/postgres.rs` `rust_cloud_guest_mailbox_accepts_before_start_and_recovers_lost_ack_and_receipt` | ADDED |
| SILENT-9 | When an agent answers a setup step and exits, its answer is what the user sees, not that it exited. | `crates/providers/src/acp/mod.rs` `a_setup_reply_is_read_though_the_agent_already_exited` | ADDED |
| SILENT-10 | A chat says it works before the agent gets the message, so the question the agent asks next, or the end of its turn, is never hidden behind "working". | `crates/engine/tests/chat_runtime.rs` `a_chat_says_it_works_before_the_agent_gets_the_message` | ADDED |
| SILENT-11 | A tool call cut off by a Stop, a shutdown or a crash never holds a chat: the next message runs, the agent reads exactly one result saying the outcome is unknown, and the call is not run again by itself. | `crates/engine/src/native_harness/tests.rs` `a_stop_during_a_wait_leaves_the_chat_usable` (and the same for a command, a file edit, a shutdown and a crash), `a_stop_on_an_open_question_leaves_a_chat_usable`, `a_stop_on_an_open_question_leaves_an_intern_usable`; `crates/harness/tests/runtime.rs` `a_message_after_a_stop_runs_and_the_cut_off_call_never_does_again`, `every_call_behind_a_cut_off_one_is_answered_in_order_and_none_runs`, `a_child_with_a_cut_off_call_goes_on_and_its_parent_answers`, `a_conversation_a_released_version_left_stuck_goes_on_with_the_next_message` | ADDED |
| SILENT-12 | A message that waits when a turn fails runs next, in the order it was sent, and is given to the model once, or it is reported as not run. It never stays taken with nobody working on it. Only a Stop, a sleep and the engine's own shutdown start nothing; the first two say so. A Stop also reaches a message that waits between two runs, and a stopped turn is never taken for a crash, which would run it again. | `crates/engine/src/native_harness/tests.rs` `messages_waiting_when_a_turn_fails_run_next`, `messages_waiting_when_two_turns_fail_run_next`; `crates/engine/tests/failed_turn_waiting.rs` `messages_waiting_when_a_program_fails_run_next`, `messages_waiting_when_a_program_does_not_start_run_next`, `messages_waiting_when_a_program_crashes_run_after_its_second_attempt`, `a_message_an_agent_took_before_its_turn_failed_is_reported`, `a_message_a_replaced_program_did_not_read_runs_next`, `a_message_an_agent_read_along_ends_with_the_turn_that_read_it`, `a_stop_while_the_first_waiting_message_is_handed_over_ends_them_all`, `a_stop_once_the_first_waiting_message_has_its_run_ends_the_rest`, `a_message_for_a_run_that_just_failed_goes_behind_the_one_that_waited`, `a_stop_the_agent_answers_at_once_is_no_crash` | ADDED |
| SILENT-13 | On a cloud computer a stopped message never runs, and one sent after the Stop is never ended by it. The order in which the server took the two decides, not when either gets to the computer or to the turn, also after a restart; `ended_by_stop` in `crates/engine/src/sessions.rs` is the one place that says so. A Stop that was for nothing ends nothing, and Retry is a new attempt, behind the Stop. This depends on two things: the server's number is a stored counter per computer that never starts again, and the computer's record of it (`cloud_command_authorizations`) does not travel with a chat that moves, so an old Stop can't end messages on another computer. What was admitted by software that kept no order goes by the computer's list and the time sent. | `crates/engine/tests/failed_turn_waiting.rs` `a_stop_ends_what_was_on_its_way_into_the_stopped_turn`, `a_stop_ends_what_was_on_its_way_after_the_stopped_turn`, `a_message_sent_after_the_stop_runs_although_the_stopped_run_had_it`, `a_stop_of_something_else_ends_nothing_on_its_way`, `a_stop_still_counts_after_a_restart_of_the_engine`; `crates/cloud-runtime/src/task_progress/executor_tests.rs` `a_stop_ends_by_the_servers_order_what_the_computer_gets_after_it`; `crates/sync/src/cloud_authority.rs` `the_last_stop_of_a_chat_is_the_one_the_server_placed_last` | ADDED |
| SILENT-14 | A question Codex asks without waiting is a card like any other: the chat waits for the person, the text isn't in the chat a second time, and the answer is heard once, in the running turn or as the next one. While Codex only waits for the answer, no model request is made: its turn is ended when it calls `sleep`, unless a command, a tool or a subagent still works. A card closed without an answer costs no request either; Codex is told with the next message, unless its process ended before that (a software switch, or a chat left idle): then the message arrives alone. A message typed in an app closes the card and goes on at once. A closed question is closed on every device, and an answer that comes too late says so in the chat, for every agent. | `crates/providers/tests/codex_questions.rs` (all; the shapes are read in Codex's source, the program is a stand-in); `crates/engine/tests/codex_question.rs` `a_computer_sleeps_with_codexs_question_open`, `a_software_switch_keeps_codexs_question`, `a_message_closes_the_card_and_a_late_answer_is_not_lost_silently`, `a_question_closed_after_the_message_joined_is_closed` | ADDED |
| SILENT-15 | When the built-in agent's model properly finishes a response without text and without a tool call, it is asked once more, with a line that is never saved. If it is empty again, the turn ends well when a tool ran since the last message that waits for an answer, or when nobody waits (a thread's report, a child's result, a background process); otherwise it fails as `empty_model_response`. A turn is asked three times at most per message. A stream that was cut, and a response that announces a tool call without one, fail as before. The second request's own failure is the one shown. Nothing empty is kept in the history, on any protocol. A request outside a conversation (a title, a summary) fails when it is empty. A child that wrote nothing tells its parent so, and so does a worker thread its Intern, never with an earlier result. | `crates/harness/tests/silent_end.rs` (all); `crates/harness/src/transport/tests.rs` `a_finished_response_without_words_is_no_failure_and_leaves_no_message` (all four protocols); `crates/engine/src/native_harness/tests.rs` `an_intern_with_nothing_to_add_ends_its_turns_well`, `a_chat_with_an_unanswered_message_goes_on`, `an_isolated_request_without_an_answer_fails`; `crates/engine/src/interns/supervision.rs` `a_turn_without_words_never_reports_the_result_before_it` | ADDED |
| SILENT-16 | Messages that reach the built-in agent in a row are each dealt with, in order; one replaces another only when it says so. | The tests only prove that the rule is sent, in the same place with every request, also in a chat an earlier version began: `crates/harness/tests/runtime.rs` `every_conversation_is_told_to_deal_with_each_waiting_message`; `crates/harness/src/transport/tests.rs` `every_protocol_sends_the_standing_instructions`. That models follow it can only be seen in the real app: with the same sentence sent as a message in the chat, all were answered in 6 of 6 rounds, and in 0 of 4 without it (staging, 2026-12-24). Check it again with a new model. | ADDED |
| SILENT-17 | A turn somebody stopped is called off in the built-in agent's saved conversation, once, with the agents it had started; a turn that ends for any other reason (crash, update, sleep, memory guard, a chat that moves) is not, and goes on. | `crates/harness/tests/runtime.rs` `a_stopped_turn_is_called_off_for_the_next_message`, `nothing_else_is_called_off`, `a_stop_calls_off_the_children_too`; `crates/harness/tests/silent_end.rs` `a_stopped_message_is_not_missing_its_answer`; `crates/harness/src/transport/tests.rs` `the_note_of_a_stopped_turn_keeps_its_place_in_every_protocol`; `crates/engine/src/native_harness/tests.rs` `a_stopped_message_runs_again_only_when_it_is_sent_again`, `a_turn_nobody_stopped_is_not_called_off`. That models obey the note can only be seen in the real app; check it again with a new model. | ADDED |
| SILENT-18 | A turn of the built-in agent never ends, and loses nothing, because its words are read slowly. What waits to be read is no more than what the turn itself wrote and got back from its tools, which its conversation keeps anyway. A message that joins a turn at work, for the model it runs on, waits for no server. | `crates/engine/src/native_harness/tests.rs` `a_slow_reader_ends_no_turn`, `a_slow_reader_still_hears_how_the_turn_ended`, `a_joining_message_never_holds_up_the_turn` | ADDED |
| SILENT-19 | A turn cut off because its runtime was stopped says the computer restarted, as after a kill. | `sessions::tests::a_turn_cut_off_by_a_stopping_runtime_says_the_computer_restarted` | ADDED |

## Before you touch turn start, harness model lookup or cloud admission, read this

- Every way a turn can fail before the agent speaks must end in a state the
  desktop renders as finished with an error. A log line is not a state.
- Never let one failed turn block the next message in the same chat.
- A run leaves its chat only through `end_run` (`crates/engine/src/sessions.rs`):
  it decides what happens to the messages the run was handed.
- A new way for a message to start asks `ended_by_stop` first.
- Never refuse a request for something in the history. What a model can't
  take is replaced in the outgoing request, in the request builder, so one
  message can't fail every later turn.
- Known and left as it is: a turn that is stopped while no agent runs it (lost
  with its computer and not back yet, or its question kept over a restart) is
  not called off (SILENT-17), so the next message may bring its work back. And
  the half reply of a stopped turn stays on screen but not in the agent's
  conversation: "go on" starts the reply again.
- Known and left as it is: after three identical tool failures in a row the
  turn pauses, and calls of the same answer that had not started yet run on
  the next message, before the agent reads it. Nothing that already ran is
  repeated: a finished call's result is saved and reused.
- An empty response is no error of the transport. `silent_end` in
  `crates/harness/src/engine.rs` is the one place that says whether a turn may
  end on it; no exception for a single tool. A new kind of message nobody
  waits on has to be named there or in the host's `awaits_answer`.
- Every wait on the model path has a bound, and a stream's inactivity clock
  moves only on model events. Never reset it on raw bytes: proxies and
  providers send keepalives while a request is queued.
- The loop that reads the built-in agent's events (`start` in
  `crates/engine/src/native_harness/runtime.rs`) hears no word, no message and
  no Stop while one of its branches waits. Don't wait there for a server while
  a turn works.
- Gate flows 1 to 3 catch this only as a timeout; read the computer's
  `rust-runtime.log` for `run failed to start` when they time out.

## Related

- [base-runtime-rollouts.md](base-runtime-rollouts.md): the 2026-12-15
  occurrence had the same first-turn message, caused by a base and runtime
  mismatch; follow-ups worked there.
- [verification-gaps.md](verification-gaps.md): the gate found this; scripts
  did not.

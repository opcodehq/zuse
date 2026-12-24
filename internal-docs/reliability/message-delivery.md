# Messages lost, blocked or sent twice on the way to a cloud computer

A person sends a message; it disappears, is refused for something they did not
do, waits with nobody to move it, or runs twice. The delivery half of
[cloud-intern-parity.md](cloud-intern-parity.md) (ZAP-41, ZAP-46, ZAP-49) and
[updates.md](updates.md) (UPD-02, UPD-20). Design:
[../foundation/one-message-pipeline.md](../foundation/one-message-pipeline.md).

## Symptom (what the user saw)

- "Couldn't send" because the computer was asleep, restarting or updating.
- A message queued from the desktop to a sleeping computer that never ran.
- A chat that refused every new message until an old one was reviewed.
- A queued message that brought back a model the person had since changed.

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-12-22 | ZUSE-306, found reading the code for the design | A wake that failed rolled back the admission, so the message was gone. | Phase 1 (#1238): the seal and the wake share a savepoint; the message waits when either fails. |
| 2026-12-22 | ZUSE-306 | Only one request shape was held while a computer was recreated. The others, including what chat apps send, were refused. | Phase 1: one `accept_tx`, and one list of reasons to hold (`messages/held.rs`). |
| 2026-12-22 | ZUSE-306 | A queued message woke a sleeping computer from a phone and not from the desktop or web. | Phase 1: every message a person sends wakes it, once. |
| 2026-12-22 | ZUSE-306 | A turn lost with its computer blocked its conversation until somebody reviewed it. | Phase 1: it is stored as already reviewed and shown as interrupted. |
| 2026-12-22 | review of phase 1, before merge | The first version held a message whose wake failed and then nobody asked for the wake again; Send now sealed its message although the wake had failed. | The drain asks again until a wake starts; Send now seals and wakes together. |
| 2026-12-22 | ZUSE-310 (`swarajbachu/intern-send-while-asleep`) | Owner on prod, 0.29.3: no way to send to an Intern whose computer slept, or for the first minute after creating one. | Folded into phase 1; the entry is in [cloud-intern-parity.md](cloud-intern-parity.md) (ZAP-53 to 55). |
| 2026-12-22 | ZUSE-306, reading the code | A computer marked a message as run when it took it, so a restart before the agent got it interrupted it. | Phase 2: marked just before the agent is called; anything earlier is delivered again. |
| 2026-12-22 | ZUSE-306, reading the code | One message's access mode became the whole computer's, and a model picked in an app lived only on the computer until a message carried it. | Phase 3: the conversation's row on the server owns its settings. They change only with an accepted message. |
| 2026-12-23 | ZUSE-306, fast flow 18 on this branch (never shipped) | The runtime was killed in the middle of a turn and a message sent meanwhile ran first. The interrupted one was sent again but not picked up: it was sealed while the other turn held the conversation, and nothing told the computer when that turn ended. It would have waited for the computer's next poll, up to a minute. The flow passed, because it only noted how often the message ran. | The server bumps the mailbox revision when a turn ends and a run waits behind it. Flow 18 now fails unless the message runs again. |
| 2026-12-23 | review of #1249, before merge | A message nobody confirmed for a minute went back to the draft, so the next Send could run it twice; it was deleted from disk before the cloud was asked and before the draft was saved, and lost with its chat when the workspace was switched. | It stays in the chat under its id, with Retry and Edit. The engine keeps a refused message until its text is saved as a draft, and any composer that opens the chat takes it up. |
| 2026-12-23 | same review | Retry could make a second message; so could a server replaced between two attempts, whose conflict read as a refusal. | Retry reads the message's record and never makes a new id; an older server's copy has an id that follows from the message's. A conflict on a message's own id means it arrived. |
| 2026-12-23 | same review | A new draft took the place on disk of a message whose files still uploaded; a pick restored after a restart undid a newer one; a second failure after Retry stayed hidden; a conversation nobody registered held up its next messages for good. | A sent draft keeps its own folder; a saved pick says what it was made on; failures are told apart by attempt; the wait has the same minute as any other. |
| 2026-12-23 | review of #1250, before merge | A chat longer than one page of history came back without its messages and settings, so the web took the server for an old one: a message just accepted disappeared, and what waited lost its reason, Retry and Dismiss. | The engine adds both to every shape of history reply, and a reply that names neither changes nothing the web already knows. |
| 2026-12-23 | review of #1250, before merge | A phone never compared the messages it held with the server's. One sent just before the app was closed stayed "unconfirmed", showed twice, or was removed on the phone while it still ran. An iPhone also stopped a send in progress when it reconnected or another chat was opened, and showed a refusal as uncertainty. | Every read of the chat settles what the phone holds; what never landed is sent again by itself as the same request; Remove asks the server first. A send is a task of its own. |
| 2026-12-23 | review of #1250, before merge | On a server without message records, sending a new message reviewed the lost one before it and the web stopped showing it, with its text. | It stays with Retry until somebody deals with it, and Dismiss puts a message that never ran back in the composer. |
| 2026-12-23 | review of #1238, before merge | An interrupted message with files could not run again: its files left the server once the agent had it, so the retry failed for good and stood in front of the queue. | Files stay on the server until the message can't run again. One whose files are gone ends as failed, without Retry, and blocks nothing. |
| 2026-12-23 | review of #1238, before merge | A chat request that started a computer and lost its turn ran twice: the server retried it and so did the Slack worker. The server took it for an app's launch. | A launch stores who sent it. The Slack worker is the only one that repeats a Slack request. |
| 2026-12-23 | review of #1238, before merge | A message behind a forced sleep, to a worker thread, or to a new Intern whose first wake failed could wait for somebody else to wake the computer. | A message is owed one wake until it started, also when its computer was awake at first and then put to sleep by force. |
| 2026-12-23 | review of #1238, before merge | Sending again across a server upgrade was refused as a conflict although the message had landed, because the app wrote a different request. A removed message could not be queued again. | Same id, sender and content is answered with the message as it is. A removed message's row is taken over. |
| 2026-12-23 | ZUSE-306, message model on the branch (never shipped) | A computer killed with a command it had taken reported that command before it asked for work again. Every later lease was refused as fenced, so the computer never got another message. | The command is handed to it once more for its answer; no command's state refuses a lease (MSG-19). |
| 2026-12-23 | ZUSE-306, message model on the branch | A computer took a command and never answered for it. The end of its lease ended nothing and the conversation stayed busy. | The attempt ends when that computer is put to sleep, and the message runs again by itself (MSG-20). |
| 2026-12-23 | ZUSE-306, message model on the branch | After a forced sleep with the plan gone, the conversation was still busy with a turn on a computer that was off. | Completing the sleep ends what the computer had (MSG-21). |
| 2026-12-23 | ZUSE-306, message model on the branch | A restarted runtime ran a turn again although the server had already taken its start: the agent may have acted. | The server answers a start before the agent is launched; a taken start is never run again (MSG-11). |
| 2026-12-23 | ZUSE-306, fast flow 7 with runtime 0.29.1 | An Intern never got the result of its worker thread and started another one, about once a minute. A computer reports the end of a turn before it stores the reply, and the server posted the report at once, so the Intern read a report without a result. The previous server has the same race and won it often enough to pass. | The report waits for the stored reply (MSG-22). Flow 7 passed with up to eight worker runs, so it now fails unless there is exactly one. |
| 2026-12-24 | review of the message model, before merge | That wait was at most 30 seconds. A worker's computer that was alive but slow to store its reply lost the result: the Intern was told that the turn failed. | No time of its own: the wait ends when the reply is stored or the server's rules for a lost or quiet computer say none will come (MSG-22). |
| 2026-12-24 | review of the message model, before merge | "Send now" on a queued message with files was refused and undone, so the click did nothing. The same message sent new was accepted. | It runs, or it is next (MSG-23). |
| 2026-12-24 | staging, message model on the branch; also in 0.29.1 to 0.29.4 | A message that joined a running turn ended the record of the message before it as `cancelled / turn-interrupted` about a second later, while its work went on. The screen looked right. Slack read it as a restarted computer and, up to this change, sent the request again. | The engine ended the first message where the agent took the second one up. A message now ends with its turn, as the turn ended (MSG-30, SLACK-27). Fast flows 11, 14 and 17 fail when a started message does not finish. |
| 2026-12-24 | code review, before merge | A message whose computer was lost before it ran showed no text on the web and the phones, and after 64 newer messages the server's first read left it out. | The first read always has it (MSG-31); the apps show it. |
| 2026-12-24 | staging | A chat deleted a second after its message was sent raised "message not started" 15 times. The rows of the message went with the computer; its timeline had no end. | The deletion ends the messages first (MSG-32). |
| 2026-12-24 | staging, real app, before merge | Six messages typed about 0.2 s apart to an Intern reached the server as 1 2 3 5 6 4. In a chat on a connected cloud computer every send was its own task, so a later message could pass one whose file or hand-over took longer. | A message takes its place in its conversation's one line when it is sent (`InLine` in `crates/ui/src/submit.rs`, MSG-37). |
| 2026-12-24 | code review, before merge | A message taken back between two attempts held up the next one until its next attempt was due, up to 5 s (15 s offline). | Taking it back ends the wait (MSG-38). |
| 2026-12-24 | acceptance tests with the released runtimes 0.26.0, 0.27.8 and 0.29.3, before merge | A computer on released software died after its agent had started and before the server heard of it. The server ran the message again by itself, so the agent was asked twice. The servers before this one never did. | The rule read "no start was reported" as "did nothing". Runtimes up to 0.29.4 start their agent without waiting for the server, so they can't vouch for that. Whether the runtime can is now written down when it takes the message (MSG-39). |
| 2026-12-24 | staging, real app, before merge; also with released computers | One message waited while the agent was in a long step, and a person pressed Stop. The chat was blocked for about 20 minutes: the waiting message stayed "delivered" and held up all later ones. With the server's fix the chat goes on, but the agent still started the stopped message, so its work could be done, and done again after Retry. | The server ends it as `interrupted` / `stopped`, with Retry. The computer has to keep the agent from starting it; computers up to 0.29.4 can't (MSG-47). |

## Root causes

1. **Eight writers for one state.** The state of a message was set in
   admission, dispatch, progress, Stop, liveness, the backstop, the queue and
   handoff, each with its own SQL and its own idea of what blocks what.
2. **Admission depended on the computer.** Accepting a message and getting a
   computer to run it were one step, so a problem with the second lost the
   first.
3. **"Not known" was treated as "ask a person".** An unknown outcome is a fact
   to show, not a reason to stop.

## Fixes that worked / fixes that didn't

- Worked in tests, not yet in the real app: everything under #1238, and the app
  half on top of it.
- Did not: holding messages one refusal code at a time (`queueWhileWaiting`,
  #1199 and before). Every new state of a computer needed another branch.

## Invariants

| ID | Invariant | Test | Status |
|---|---|---|---|
| MSG-1 | Only `runtime/messages/transitions.rs` writes the state of a message or its attempt, and each state has the writers the test lists. | `crates/cloud/src/runtime/messages/writers_lint.rs` `each_message_transition_has_exactly_one_writer` | ADDED |
| MSG-2 | Every combination of stored facts has exactly one state, and it is computed in one function. | `crates/cloud/src/runtime/messages/state.rs` `every_combination_of_facts_has_one_state` | ADDED |
| MSG-3 | A message the server accepted is never lost because its computer cannot take it or cannot wake: it waits with a reason and runs once. A failed wake is asked for again; a wake that started is not repeated. | `crates/cloud/src/runtime/admission_batch/tests/message_record.rs` `a_message_whose_wake_fails_waits_and_wakes_the_computer_once_it_can` | ADDED |
| MSG-4 | A message to a sleeping computer wakes it once, whatever app sent it. An ordinary agent on another computer does not. | same file, `a_queued_message_wakes_a_sleeping_computer_once_whoever_sent_it` | ADDED |
| MSG-5 | An interrupted message never blocks its conversation, on this server or the one before it. | same file, `an_interrupted_message_never_blocks_its_conversation` | ADDED |
| MSG-6 | The same message sent again is answered with the one the server has, whoever sends it and whatever the bytes. It is never a second message. | same file, `a_message_sent_at_once_has_a_record_and_the_same_one_again_is_not_a_second`, `sending_again_never_makes_a_second_message`; `routes.rs` `the_same_id_with_other_bytes_answers_the_stored_receipt` | ADDED |
| MSG-7 | The previous server can read, promote and add messages on rows this server wrote, and the reverse. | same file, `a_rolled_back_server_loses_no_message_and_a_new_one_reads_what_it_left` (runs that server's SQL, not its binary) | ADDED |
| MSG-8 | Requests from the released app (0.29.4) are accepted unchanged through the one adapter (`messages/legacy.rs`), and the fields it reads keep their meaning. | same file, `released_apps_send_and_read_what_they_always_did`; `routes.rs` `each_request_of_the_released_app_gets_the_reply_it_reads` | ADDED |
| MSG-9 | A message its computer had, but no agent got, survives a restart on the same disk and runs once. | same file, `a_restarted_computer_keeps_the_messages_it_had`; `crates/cloud-runtime/src/task_progress.rs` `a_crash_before_the_claim_runs_the_message_once_when_the_server_kept_it` | ADDED |
| MSG-10 | A message that ended on the server while its computer was away never runs there afterwards. | same files, `a_message_that_ended_while_its_computer_was_away_is_not_reopened`, `a_message_the_server_gave_up_never_runs_after_a_crash` | ADDED |
| MSG-11 | A lost message runs again by itself only when its attempt never started, at most three times. Once the server took its start, a lost turn ends and a person is offered Retry. Only a runtime that waits for the server before it starts its agent can say that an attempt never started (MSG-39). | `message_record.rs` `a_turn_whose_start_the_server_never_took_runs_again_by_itself`, `a_turn_that_ran_is_not_run_again_by_itself_though_it_said_it_had_not_acted`, `a_runtime_that_restarts_after_its_start_was_taken_does_not_run_the_turn`, `a_runtime_that_restarts_before_its_start_was_taken_runs_the_turn_once` | ADDED |
| MSG-12 | A message an agent may have started is reported interrupted, never run again by its computer. | `task_progress.rs` `a_crash_after_the_claim_reports_the_message_interrupted` | ADDED |
| MSG-13 | A conversation's settings are those of its latest accepted message, in one order. A queued message keeps its own, and promoting it changes nothing. | `message_record.rs` `a_conversations_settings_are_those_of_its_latest_message` | ADDED |
| MSG-14 | A message for the running turn joins it whatever settings it names. Settings the computer offers apply from the next turn; settings it does not offer are not taken over and the record says so (`settingsKept`). With no turn running, or for a message that runs or queues, they are refused. | `steer_settings.rs` `a_steer_with_other_settings_joins_the_running_turn_and_the_new_settings_apply_to_the_next_turn`, `a_steer_naming_a_model_that_is_not_offered_joins_the_turn_and_the_conversation_keeps_its_settings`, `a_steer_naming_a_model_that_is_not_offered_is_refused_when_no_turn_runs`; `routes.rs` `a_model_that_is_not_offered_is_refused_for_every_intent` | ADDED |
| MSG-15 | The end of a turn tells the computer to ask for work when a run was sealed behind that turn. | `message_record.rs` `an_interrupted_message_runs_right_after_the_turn_that_overtook_it` | ADDED |
| MSG-16 | An interrupted message runs again with its files, or ends as failed. It never stands in front of the queue. | `message_record.rs` `an_interrupted_message_with_files_runs_again_with_them`; `asset_release.rs` | ADDED |
| MSG-17 | A message that waits is owed one started wake, also after a forced sleep. A wake that fails is asked for three times, then the message says the computer needs attention. | `message_record.rs` `a_forced_sleep_wakes_again_for_what_still_waits`, `a_wake_that_fails_is_asked_three_times_then_the_computer_needs_attention`; `intern_sends.rs` `a_new_intern_asleep_wakes_once_it_can` | ADDED |
| MSG-18 | A message that landed is not refused when it is sent again in another shape. A chat app's request is run again by the server's rule only; the chat app never repeats it. | `message_record.rs` `a_message_that_landed_is_not_refused_in_another_shape`, `a_chat_apps_lost_turn_runs_again_only_by_the_servers_rule` | ADDED |
| MSG-19 | One command's state never refuses its computer's whole lease: a restarted computer that reports a kept command before it leases is handed that command once more. | `message_record.rs` `a_restarted_computer_that_reports_a_kept_command_first_still_gets_its_lease` | ADDED |
| MSG-20 | A command a computer took and never answers for does not keep its conversation busy for ever: the attempt ends when that computer is put to sleep, and the message, never started, runs again once. | `message_record.rs` `a_computer_that_never_answers_for_a_command_it_took_does_not_keep_the_conversation_busy` | ADDED |
| MSG-21 | A computer put to sleep by force has no turn left on it, with or without a runtime to ask and with or without a plan. Only a question still waits. | `message_record.rs` `a_forced_sleep_ends_the_turn_its_computer_had` | ADDED |
| MSG-22 | A worker thread's report is posted to its Intern once the reply of the turn it reports can be read, however slow the worker's computer is. When that computer sleeps, is gone, has a new disk, missed its renewal or was quiet for as long as a computer may be, and the reply is not there, the one report says that the turn failed (`runtime_lost`). One task runs one worker thread. | `intern_reports.rs` `a_worker_report_is_posted_once_the_turns_reply_can_be_read`, `a_worker_report_whose_reply_never_comes_is_one_failed_report_with_a_code`, `a_worker_report_finds_the_reply_of_a_computer_that_is_gone`; fast flow 7 counts the worker runs | ADDED |
| MSG-23 | A queued message a person sends now is never refused because the turn can't take it. With nothing running it runs, files and paused queue included; otherwise it is the first of the waiting and runs next. | `routes.rs` `a_message_with_files_sent_now_runs_when_nothing_else_does`, `a_queued_message_sent_now_joins_the_turn_or_runs_next_and_never_stops_it` | ADDED |
| MSG-24 | Sending a message now never stops the running turn; only Stop does. The released app's `send-now` (0.29.4) still does, in `messages/legacy.rs`. | `routes.rs` `a_queued_message_sent_now_joins_the_turn_or_runs_next_and_never_stops_it`, `the_released_app_steers_and_sends_now_as_it_always_did` | ADDED |
| MSG-25 | A crash while a message is on its way shows it once. A cloud message leaves the disk's drafts when it is sent, a local one when it is saved; from then on it comes back as the message. If it comes back as a draft, it is saved again. | `crates/ui/src/composer/draft_disk/tests.rs` `a_crash_while_a_message_is_on_its_way_shows_it_once` | ADDED |
| MSG-26 | What becomes of a message does not depend on the composer that sent it. Closing the chat (a workspace switch) and opening it again shows what is on its way and gives back what was refused. | same file, `a_chat_closed_in_the_middle_of_a_send_loses_nothing` | ADDED |
| MSG-27 | A sent, accepted or refused message looks the same in a local and a cloud chat: in the chat at once, and back in the draft with the reason when refused. | `crates/ui/src/composer/cloud/sending/tests.rs` `a_message_looks_the_same_in_a_local_and_a_cloud_chat` | ADDED |
| MSG-28 | A cloud chat has one record of its settings. A pick shows at once and is the conversation's once a message carries it; one restored with a draft gives way to a newer one of the same setting; the running turn is shown with the settings it started with. | `crates/ui/src/cloud_settings.rs` `a_pick_shows_at_once_and_is_settled_by_the_message_that_carries_it`, `a_restored_pick_never_undoes_a_newer_one_of_the_same_setting`, `the_running_turn_keeps_the_settings_it_started_with` | ADDED |
| MSG-29 | The web sends, acts on and reads messages in the contract's shapes, checked against the same fixture files as the server. | `apps/web-solid/src/features/composer/messages/contract.test.ts` | ADDED |
| MSG-30 | A message whose turn takes in another one ends when that turn ends, with that turn's outcome. It is cancelled only when a person stopped the turn; a Stop, a question kept across a restart and a further message work whichever of the turn's messages they name. | `crates/engine/tests/chat_runtime.rs` `a_message_another_one_joins_ends_with_their_turn`, `a_joined_turn_that_fails_fails_for_each_of_its_messages`, `a_stop_that_names_either_message_of_a_joined_turn_stops_it`, `a_question_of_a_joined_turn_is_kept_for_each_of_its_messages`; `message_record.rs` `a_message_another_one_joined_ends_with_their_turn`; the message model `steer_with_other_settings_joins_the_running_turn`; fast flows 11, 14 and 17 | ADDED |
| MSG-31 | A message that ended without running is in no history, so its record keeps its text and the names of its files for as long as the chat exists, in every read, also when its computer is gone (`MessageRecord::settled`). | `routes.rs` `a_message_that_never_ran_keeps_its_text_and_files_as_long_as_the_chat` | ADDED |
| MSG-32 | Deleting a computer ends its messages in the same transaction: waiting ones are removed, running ones cancelled (`computer-deleted`). None is stuck afterwards. | `timeline.rs` `deleting_a_computer_ends_its_messages` | ADDED |
| MSG-37 | This computer's engine gets a cloud conversation's messages one at a time, in the order they were sent, from every composer. One whose file is uploading keeps its place; one that failed leaves the line; chats don't wait for each other; closing the chat drops none. | `crates/ui/src/composer/cloud/sending/tests.rs` `a_message_uploading_its_file_keeps_its_place`, `a_message_whose_upload_fails_leaves_the_line`, `a_chat_left_or_closed_keeps_its_line` | ADDED |
| MSG-38 | A message taken back holds up no other: its attempt, or its wait for the next one, ends at once. | `crates/engine/src/submit/tests.rs` `a_message_taken_back_between_attempts_holds_up_no_other` | ADDED |
| MSG-39 | What a computer on released software (up to 0.29.4) was given is never run again by itself: lost, it ends at Retry on its first attempt, whatever software that computer comes back on, and whether or not it answered. The same goes for an attempt the previous server handed out. A message no computer was given runs on whatever comes back. | `crates/cloud/src/runtime/admission_batch/tests/message_record.rs` `what_a_released_computer_took_is_never_run_again_by_itself`, `an_attempt_the_previous_server_handed_out_is_never_run_again_by_itself`; the message model `gap_turn_an_old_runtime_took_is_not_run_again_by_itself`; with released runtimes, `crates/cloud/tests/postgres.rs` `rust_cloud_turn_lost_before_the_server_heard_of_it_is_asked_once`, where the agent is counted: 0.26.0, 0.27.8 and 0.29.3 asked it twice before | ADDED |
| MSG-47 | A message that waited when a person pressed Stop ends as stopped, with Retry; the one the Stop was pressed for is cancelled without. What is sent next runs, in order. The stopped waiting message never reaches the model. Known limit: a computer up to 0.29.4 still gives it to the model once. | Fast flow 26, also on released computers (`scripts/old-runtime-flows.sh`). There it names the limit in each run and is red when it no longer shows. | ADDED |

## Before you touch X, read this

1. A new reason a computer cannot take a message is a row in
   `messages/held.rs`, never a refusal.
2. Never write `state` on `zuse_rust_task_command_queue` or
   `zuse_rust_task_command_execution` elsewhere. Add or extend a function in
   `transitions.rs`.
3. A new column must be nullable or defaulted, and `state_of` must work without
   it: the previous server leaves it empty.
4. A new way to send ends in `accept_message` or `accept_tx`.
5. A field an older computer cannot read goes only to one whose runtime
   advertises it (`rust-message-lifecycle-v1`). Do not add another capability.
6. A new exception for a released app belongs in `messages/legacy.rs`, never in
   the shared path.
7. A message asks for one wake. Do not add a timer that wakes a computer.
8. In the app, a new way to send ends in `crates/ui/src/submit.rs`. Do not call
   `CLOUD_TASK_COMMAND` for a message, and do not add a check for the server's
   version outside `crates/engine/src/submit/relayed`.
9. Never give a message's text back to the draft on a guess, and never mint a
   new id for a message that was handed over. `Verb::Dismiss` comes after the
   draft is on disk (`Composer::drop_returned`).

## Related

- [cloud-intern-parity.md](cloud-intern-parity.md), [updates.md](updates.md),
  [version-skew.md](version-skew.md), [machine-cost.md](machine-cost.md)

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
| 2026-12-22 | ZUSE-306, reading the code | One message's access mode became the whole computer's, and a model picked in an app lived only on the computer until a message carried it. | Phase 3: the conversation's row on the server owns its settings, with a revision. |
| 2026-12-22 | ZUSE-306, found reading the desktop code | Three separate send paths (local queue command, cloud task command, Intern hold-and-resend), each with its own copy shown in the chat, its own retry and its own failure text. | App half (`foundation-one-submit-path`): one `submit` module in the engine, with one adapter per place a chat lives. |
| 2026-12-22 | ZUSE-306, same reading | A chat's model, mode and access were kept in about 16 places, so a pick could be undone by a late read or ignored by the next message. | App half: one record per cloud chat (`crates/ui/src/cloud_settings.rs`); a local chat keeps its engine row as the only owner. |
| 2026-12-23 | ZUSE-306, fast flow 18 on this branch (never shipped) | The runtime was killed in the middle of a turn and a message sent meanwhile ran first. The interrupted one was sent again but not picked up: it was sealed while the other turn held the conversation, and nothing told the computer when that turn ended. It would have waited for the computer's next poll, up to a minute. The flow passed, because it only noted how often the message ran. | The server bumps the mailbox revision when a turn ends and a run waits behind it. Flow 18 now fails unless the message runs again. |
| 2026-12-23 | review of #1238, before merge | An interrupted message with files could not run again: its files left the server once the agent had it, so the retry failed for good and stood in front of the queue. | Files stay on the server until the message can't run again. One whose files are gone ends as failed, without Retry, and blocks nothing. |
| 2026-12-23 | review of #1238, before merge | A chat request that started a computer and lost its turn ran twice: the server retried it and so did the Slack worker. The server took it for an app's launch. | A launch stores who sent it. The Slack worker is the only one that repeats a Slack request. |
| 2026-12-23 | review of #1238, before merge | A message behind a forced sleep, to a worker thread, or to a new Intern whose first wake failed could wait for somebody else to wake the computer. | A message is owed one wake until it started, also when its computer was awake at first and then put to sleep by force. |
| 2026-12-23 | review of #1238, before merge | Sending again across a server upgrade was refused as a conflict although the message had landed, because the app wrote a different request. A removed message could not be queued again. | Same id, sender and content is answered with the message as it is. A removed message's row is taken over. |
| 2026-12-23 | review of #1250, before merge | A chat longer than one page of history came back without its messages and settings, so the web took the server for an old one: a message just accepted disappeared, and what waited lost its reason, Retry and Dismiss. | The engine adds both to every shape of history reply, and a reply that names neither changes nothing the web already knows. |
| 2026-12-23 | review of #1250, before merge | A phone never compared the messages it held with the server's. One sent just before the app was closed stayed "unconfirmed", showed twice, or was removed on the phone while it still ran. An iPhone also stopped a send in progress when it reconnected or another chat was opened, and showed a refusal as uncertainty. | Every read of the chat settles what the phone holds; what never landed is sent again by itself as the same request; Remove asks the server first. A send is a task of its own. |
| 2026-12-23 | review of #1250, before merge | On a server without message records, sending a new message reviewed the lost one before it and the web stopped showing it, with its text. | It stays with Retry until somebody deals with it, and Dismiss puts a message that never ran back in the composer. |
| 2026-12-23 | review of #1249, before merge | A message nobody confirmed for a minute went back to the draft, so the next Send could run it twice; it was deleted from disk before the cloud was asked and before the draft was saved, and lost with its chat when the workspace was switched. | It stays in the chat under its id, with Retry and Edit. The engine keeps a refused message until its text is saved as a draft, and any composer that opens the chat takes it up. |
| 2026-12-23 | same review | Retry could make a second message; so could a server replaced between two attempts, whose conflict read as a refusal. | Retry reads the message's record and never makes a new id; an older server's copy has an id that follows from the message's. A conflict on a message's own id means it arrived. |
| 2026-12-23 | same review | A new draft took the place on disk of a message whose files still uploaded; a pick restored after a restart undid a newer one; a second failure after Retry stayed hidden; a conversation nobody registered held up its next messages for good. | A sent draft keeps its own folder; a saved pick says what it was made on; failures are told apart by attempt; the wait has the same minute as any other. |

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
| MSG-6 | The same message sent again is answered with the one the server has, only to the person who sent it. | same file, `a_message_sent_at_once_has_a_record_and_the_same_one_again_is_not_a_second`, `sending_again_answers_only_the_person_who_sent_it` | ADDED |
| MSG-7 | The previous server can read, promote and add messages on rows this server wrote, and the reverse. | same file, `a_rolled_back_server_loses_no_message_and_a_new_one_reads_what_it_left` (runs that server's SQL, not its binary) | ADDED |
| MSG-8 | Requests from 0.29.3, the web and the phones are accepted unchanged, and the fields they read keep their meaning. | same file, `released_apps_send_and_read_what_they_always_did` | ADDED |
| MSG-9 | A message its computer had, but no agent got, survives a restart on the same disk and runs once. | same file, `a_restarted_computer_keeps_the_messages_it_had`; `crates/cloud-runtime/src/task_progress.rs` `a_crash_before_the_claim_runs_the_message_once_when_the_server_kept_it` | ADDED |
| MSG-10 | A message that ended on the server while its computer was away never runs there afterwards. | same files, `a_message_that_ended_while_its_computer_was_away_is_not_reopened`, `a_message_the_server_gave_up_never_runs_after_a_crash` | ADDED |
| MSG-11 | An interrupted message is retried by itself at most three times, told that it was cut off; then a person is offered Retry. | `message_record.rs` `an_interrupted_message_runs_again_three_times_then_offers_retry` | ADDED |
| MSG-12 | A message an agent may have started is reported interrupted, never run again by its computer. | `task_progress.rs` `a_crash_after_the_claim_reports_the_message_interrupted` | ADDED |
| MSG-13 | A conversation's settings are its latest pick or accepted message, in one order. A queued message keeps its own, and promoting it changes nothing. A pick wakes no computer. | `message_record.rs` `a_conversations_settings_are_its_latest_pick_or_message` | ADDED |
| MSG-14 | A pick made on the computer reaches the server, and a change from the server is never sent back. | `message_record.rs` `a_pick_made_on_the_computer_is_the_conversations_until_the_part_is_off`; `crates/cloud-runtime/src/engine/settings.rs` `a_pick_made_here_goes_to_the_server_and_a_change_from_there_does_not` | ADDED |
| MSG-15 | The end of a turn tells the computer to ask for work when a run was sealed behind that turn. | `message_record.rs` `an_interrupted_message_runs_right_after_the_turn_that_overtook_it`; fast flow 18 expects the interrupted message to reach the model a second time | ADDED |
| MSG-16 | An interrupted message runs again with its files, or ends as failed. It never stands in front of the queue. | `message_record.rs` `an_interrupted_message_with_files_runs_again_with_them`; `asset_release.rs` | ADDED |
| MSG-17 | A message that waits is owed one started wake, also after a forced sleep. | `message_record.rs` `a_forced_sleep_wakes_again_for_what_still_waits`; `intern_sends.rs` `a_new_intern_asleep_wakes_once_it_can` | ADDED |
| MSG-18 | A message that landed is not refused when it is sent again in another shape. A chat request is repeated by its chat app only. | `message_record.rs` `a_message_that_landed_is_not_refused_in_another_shape`, `a_launch_from_a_chat_app_is_the_chat_apps_to_retry` | ADDED |
| MSG-19 | A message keeps one id from Send to its last retry. No answer means the same id goes again; after a minute online it is shown as unconfirmed, in the chat and never in the draft. Retry sends the same id; Edit gets the text back only when the cloud says it does not have the message. | `crates/engine/src/submit/tests.rs` `an_unanswered_message_goes_again_under_its_id_and_the_next_one_waits_its_turn`, `a_minute_without_an_answer_shows_not_sent_and_retry_keeps_the_id`; `crates/ui/src/composer/cloud.rs` `an_unconfirmed_message_stays_in_the_chat_and_retry_is_the_same_message`, `edit_takes_an_unconfirmed_message_back_once_the_cloud_says_it_has_it_not`, `a_message_the_history_lists_confirms_itself` | ADDED |
| MSG-20 | A message the server has not confirmed survives quitting the app. | same file, `an_unconfirmed_message_survives_quitting_and_an_accepted_one_is_forgotten` | ADDED |
| MSG-21 | The difference between a server with message records and the one before it stays inside the engine's cloud adapter. The older server's review gate never reaches a person. | `crates/engine/src/submit/relayed/tests.rs` `a_server_with_records_gets_one_shape_and_an_older_one_its_own`, `an_older_servers_review_gate_never_reaches_anyone` | ADDED |
| MSG-22 | A sent, accepted or refused message looks the same in a local and a cloud chat: in the chat at once, and back in the draft with the reason when refused. | `crates/ui/src/composer/cloud.rs` `a_message_looks_the_same_in_a_local_and_a_cloud_chat` | ADDED |
| MSG-23 | A cloud chat has one record of its settings. A pick shows at once, a late read never undoes it, and the running turn keeps the settings it started with. | `crates/ui/src/cloud_settings.rs` `a_pick_shows_at_once_is_saved_for_everyone_and_keeps_others_changes`, `the_running_turn_keeps_the_settings_it_started_with`, `an_older_server_learns_a_pick_from_the_next_message` | ADDED |
| MSG-24 | A crash while a message is on its way shows it once: its draft stays on disk until the message is saved, and is off the disk from then on. If the message comes back as a draft, it is saved again. | `crates/ui/src/composer/draft_disk/tests.rs` `a_crash_while_a_message_is_on_its_way_shows_it_once` | ADDED |
| MSG-25 | A message is always saved somewhere: the engine lets go of an unconfirmed one only on the cloud's answer, and of a refused one only once its text is on disk as a draft. | `crates/engine/src/submit/tests.rs` `an_unconfirmed_message_is_kept_until_the_cloud_says_what_became_of_it`, `a_message_taken_back_is_kept_until_its_text_is_somewhere_else`; `crates/ui/src/composer/draft_disk/tests.rs` `a_refused_message_is_dropped_only_once_its_draft_is_saved` | ADDED |
| MSG-26 | What becomes of a message does not depend on the composer that sent it. Closing the chat (a workspace switch) and opening it again shows what is pending and returns what was refused, naming files that must be attached again. | same file, `a_chat_closed_in_the_middle_of_a_send_loses_nothing`; `crates/ui/src/composer/cloud.rs` `a_pending_message_is_there_when_its_chat_opens_again`, `a_recovered_message_names_the_files_it_lost` | ADDED |
| MSG-27 | Retry never makes a second message: one already retried counts as retried, and an older server gets the same copy however often it is asked. A failure after Retry is shown again. | `crates/engine/src/submit/relayed/tests.rs` `retry_never_makes_a_second_message`, `an_older_server_gets_one_copy_however_often_it_is_retried`; `crates/ui/src/composer/cloud/outcome.rs` `a_message_that_fails_again_after_retry_says_so` | ADDED |
| MSG-28 | A conflict on a message's own id means the server has the message. | `crates/engine/src/submit/relayed/tests.rs` `an_id_the_server_already_has_is_a_message_it_took` | ADDED |
| MSG-29 | Only a computer that is updating is waited for without a clock. Any other wait ends after a minute, so the next messages of the chat go. | same file, `an_unregistered_conversation_does_not_wait_forever`; `crates/engine/src/submit/tests.rs` `waiting_for_an_updating_computer_is_never_a_failure` | ADDED |
| MSG-30 | A draft being sent has its own copy on disk from the moment of Send; the next draft never replaces it. A pick restored with a draft gives way to a newer one of the same setting. | `crates/ui/src/composer/draft_disk/tests.rs` `a_new_draft_leaves_the_message_still_uploading_on_disk`; `crates/ui/src/cloud_settings.rs` `a_restored_pick_never_undoes_a_newer_one_of_the_same_setting` | ADDED |
| MSG-31 | The web and the phones send, act on and read messages in the contract's shapes, checked against the same fixture files as the server. | `apps/web-solid/src/features/composer/messages/contract.test.ts`; `apps/ios/Tests/ZuseCoreTests/CloudMessageTests.swift`; `apps/android/core/src/test/kotlin/sh/zuse/core/CloudMessageTests.kt` | ADDED |
| MSG-32 | On the web and the phones, waiting for a computer is never shown as a failure or a queue, and only a clear refusal is final. | same files; `apps/web-solid/src/features/composer/messages/client.test.ts` | ADDED |
| MSG-33 | Every history reply carries the conversation's messages and settings: from the computer or the saved copy, whole, first page or older page. | `crates/engine/src/cloud/hosted_tests.rs` `every_reply_of_a_long_history_carries_its_messages_and_settings` (70 entries) | ADDED |
| MSG-34 | A message a phone holds is settled by the server's records: one that arrived shows once and leaves the phone, one that did not is sent again as the very same request, and neither a reconnect nor another chat stops it. | `apps/android/app/src/test/kotlin/sh/zuse/android/CloudOutboxTests.kt`; `apps/ios/ModelTests/CloudOutboxTests.swift` (runs only when the native workflow is started by hand) | ADDED |
| MSG-35 | A message first asked for in the shape of an older server is only ever repeated in that shape; the new shape under its id is refused as different content. | `crates/cloud/src/runtime/admission_batch/tests/message_record.rs` `a_message_with_files_is_sent_again_only_as_it_first_was` | ADDED |
| MSG-36 | On an older server a lost message never blocks the next one and never disappears with its text. | `apps/web-solid/src/features/composer/messages/client.test.ts` | ADDED |


## Before you touch X, read this

1. A new reason a computer cannot take a message is a row in
   `messages/held.rs`, never a refusal.
2. Never write `state` on `zuse_rust_task_command_queue` or
   `zuse_rust_task_command_execution` elsewhere. Add or extend a function in
   `transitions.rs`.
3. A new column must be nullable or defaulted, and `state_of` must work without
   it: the previous server leaves it empty.
4. A new way to send ends in `accept_message` or `accept_tx`.
5. A field a computer reads goes only to one whose runtime advertises it
   (`rust-message-lifecycle-v1`, `rust-conversation-settings-v1`).
6. On the computer, write settings that came from the server below
   `SettingsRpc`, or they are sent back.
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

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
| 2026-12-22 | ZUSE-306, found reading the desktop code | Three separate send paths (local queue command, cloud task command, Intern hold-and-resend), each with its own copy shown in the chat, its own retry and its own failure text. | App half (`foundation-one-submit-path`): one `submit` module in the engine, with one adapter per place a chat lives. |
| 2026-12-22 | ZUSE-306, same reading | A chat's model, mode and access were kept in about 16 places, so a pick could be undone by a late read or ignored by the next message. | App half: one record per cloud chat (`crates/ui/src/cloud_settings.rs`); a local chat keeps its engine row as the only owner. |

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
| MSG-9 | A message keeps one id from Send to its last retry. No answer means the same id goes again; a minute online without an answer reads as not sent, and waiting for a computer is never a failure. | `crates/engine/src/submit/tests.rs` `an_unanswered_message_goes_again_under_its_id_and_the_next_one_waits_its_turn`, `a_minute_without_an_answer_shows_not_sent_and_retry_keeps_the_id`, `waiting_for_an_updating_computer_is_never_a_failure` | ADDED |
| MSG-10 | A message the server has not confirmed survives quitting the app. | same file, `an_unconfirmed_message_survives_quitting_and_an_accepted_one_is_forgotten` | ADDED |
| MSG-11 | The difference between a server with message records and the one before it stays inside the engine's cloud adapter. The older server's review gate never reaches a person. | `crates/engine/src/submit/relayed/tests.rs` `a_server_with_records_gets_one_shape_and_an_older_one_its_own`, `an_older_servers_review_gate_never_reaches_anyone` | ADDED |
| MSG-12 | A sent, accepted or refused message looks the same in a local and a cloud chat: in the chat at once, and back in the draft with the reason when refused. | `crates/ui/src/composer/cloud.rs` `a_message_looks_the_same_in_a_local_and_a_cloud_chat` | ADDED |
| MSG-13 | A cloud chat has one record of its settings. A pick shows at once, a late read never undoes it, and the running turn keeps the settings it started with. | `crates/ui/src/cloud_settings.rs` `a_pick_shows_at_once_is_saved_for_everyone_and_keeps_others_changes`, `the_running_turn_keeps_the_settings_it_started_with`, `an_older_server_learns_a_pick_from_the_next_message` | ADDED |

## Before you touch X, read this

1. A new reason a computer cannot take a message is a row in
   `messages/held.rs`, never a refusal.
2. Never write `state` on `zuse_rust_task_command_queue` or
   `zuse_rust_task_command_execution` elsewhere. Add or extend a function in
   `transitions.rs`.
3. A new column must be nullable or defaulted, and `state_of` must work without
   it: the previous server leaves it empty.
4. A new way to send ends in `accept_message` or `accept_tx`.
5. A message asks for one wake. Do not add a timer that wakes a computer.
6. In the app, a new way to send ends in `crates/ui/src/submit.rs`. Do not call
   `CLOUD_TASK_COMMAND` for a message, and do not add a check for the server's
   version outside `crates/engine/src/submit/relayed`.

## Related

- [cloud-intern-parity.md](cloud-intern-parity.md), [updates.md](updates.md),
  [version-skew.md](version-skew.md), [machine-cost.md](machine-cost.md)

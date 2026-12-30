# Failures that take hours to find

## Symptom

A person reports "my message was lost", "the Intern stayed asleep" or "the
upload failed". Finding what happened means reading the desktop log from
their Mac, `docker logs` of five server containers and the computer's runtime
log by hand, and matching lines by timestamp. Each of the bugs below took
hours to locate before any fix could start.

## Occurrences

| Date | Where | What made it slow |
|---|---|---|
| 2026-12-16 | Five desktop bugs missed by API-only checks | Nothing on the server said what the desktop saw; no shared id. |
| 2026-12-22 | ZUSE-309 image upload failed after a workspace switch | The screen showed a sentence without a code; the cause was only in the desktop log. |
| 2026-12-22 | ZUSE-310 message to a sleeping or new Intern left unanswered | The wake, the delivery and the turn are logged by three processes under three ids. |
| 2026-12-27 | Production: no new cloud computer could start from 15:55Z; the provider account was full | Nothing measured how full the account was, and the operator alerts that did exist, about other things, went to a table and the log, where nobody read them. A person reported it first. |
| 2026-12-23 | Staging round 2, flow 14 needed a second attempt ("cause unknown") | The api container's log began at its last deploy; the first attempt's lines were gone. |

## Root causes

1. **No id shared by the hops.** 1,422 log calls; `workspace` is on 212 lines,
   `message_id` on 9, `command_id` on 9. The server makes no request id.
2. **The screen drops the code.** The desktop has 121 failure sentences on the
   cloud path; 12 carry a code. iPhone shows "Delivery unconfirmed" alone.
3. **Logs do not last.** Server containers logged to `json-file`, which is
   deleted with the container on every deploy. The computer's
   `rust-runtime.log` is unreachable while it sleeps and gone when it is
   rebuilt. The desktop keeps the current and the previous launch only.
4. **No one place to ask.** Five containers, two files, several tables.
5. **Nothing watches.** A message that never becomes terminal raises nothing.

## Fixes that worked

- `scripts/trace.py`: one command that merges the server containers, the
  stored records, the timeline table and supplied desktop and runtime log
  files for a workspace, conversation, command, message or reference, with
  secrets and content removed. Works against servers as they are today.
- `crates/message-trace`: one closed list of events, one table of reasons
  with their sentences, one reference derived from the message id, one set of
  field names, and a diagnostics bundle that holds listed fields only.
- `zuse_rust_message_events` (0118): the durable timeline, kept 30 days.

Not fixed here: server container logs are still deleted by every deploy (root
cause 3). Moving them to the host journal is proposed on its own branch,
`swarajbachu/server-logs-survive-deploys`, and must be tried on staging before
it merges, because staging and production share one compose file. Until then
the stored timeline is the only server record that outlives a deploy.

## Fixes that didn't

- Appending `(code)` to some sentences (`action_failure_message`): 12 of 121,
  and `task_rejection` still dropped the code before the UI.
- Logging more at each failure point without shared field names: the lines
  exist but cannot be joined.

## Invariants

| ID | Invariant | Test | Status |
|---|---|---|---|
| TRACE-1 | Every app and the trace command compute the same reference for a message id. | `reference::tests::shared_vectors`, `test_trace.References` (one fixture) | Added |
| TRACE-2 | Event names and reason codes, once shipped, are never renamed or removed. | `event::tests::shipped_names_never_change`, `code::tests::the_fixture_is_the_table` | Added |
| TRACE-3 | Text cannot reach the timeline: a code must be code-shaped, a detail is a number, a flag or an id-shaped word. | `store::tests::text_cannot_be_stored_as_a_code_an_id_or_a_detail` | Added |
| TRACE-4 | Writing the timeline never fails the transition it describes, also when the table is missing. | `store::tests::a_failed_write_never_fails_the_transition_around_it` | Added |
| TRACE-5 | A diagnostics bundle holds a value only if it stood directly after one of the field names listed in `bundle.rs` and is a number, an id-shaped word (letters, digits, `_`, `:`, `-`, at most 128) or a lowercase route template. Sentences, quoted text, error text, paths, file names, links and email addresses cannot be in it. Not ruled out, because the log file is text: one id-shaped word a person typed, if the app logged their text unquoted and it read `<listed name>=<word>`. | `bundle::tests::nothing_secret_or_personal_can_be_in_a_bundle`, `a_listed_name_does_not_let_a_sentence_a_path_or_a_file_name_through`, `text_after_the_fields_or_in_an_open_quote_ends_the_line` | Added |
| TRACE-10 | The trace command's output is redacted by patterns, a best effort for an operator's terminal and not a guarantee: it removes every case in `scripts/fixtures/trace-redaction.json` (secrets by field name at any length, everything after `Authorization`, connection strings, URL paths and queries, labelled or quoted content, paths, document and media file names, email addresses, long opaque values). Unlabelled, unquoted free text stays. | `test_trace.Redaction` | Added |
| TRACE-6 | The trace command runs only `docker inspect`, `docker logs`, `journalctl` and SQL inside `BEGIN READ ONLY`; its one write is a private temporary file with the query text on the host, removed afterwards. It never selects an envelope, ciphertext or actor, never runs a command of the caller's, and checks ids before they reach a shell or a query. It reads a container from the log it writes to now, never from a stale one. | `test_trace.Reads`, `test_trace.Source` | Added |
| TRACE-11 | Every operator alert is told to the operator in a Slack direct message, once each time it opens and again until Slack took it. It goes to a person, never to a channel. | `crates/cloud/src/slack/alerts.rs` tests; `an_alert_is_told_once_each_time_it_opens` (PostgreSQL) | Added |
| TRACE-12 | A provider account that is 85% full, and an account with a plan for a day and no chat, each raise an operator alert that closes by itself. | `crates/cloud/src/runtime/provider_reconciliation/tests.rs` `a_nearly_full_provider_account_is_flagged_until_there_is_room`, `a_customer_with_a_plan_and_no_chat_is_flagged_until_they_start_one` (PostgreSQL) | Added |
| TRACE-7 | Every event is a resting place or has a deadline after which the message is reported stuck. | `store::tests::every_event_is_either_a_resting_place_or_has_a_deadline`, `only_messages_sitting_where_none_should_are_stuck` | Added |
| TRACE-8 | Every user-visible failure on the message path ends with `(code) Reference: <ref>`. | MISSING. Per app: render each row of `fixtures/codes.json` for a failed and a held message and assert the code and `ref_of(messageId)` are in the visible text. Catches a sentence that drops its code (ZUSE-309). | Missing |
| TRACE-9 | Every transition writer records its event. | MISSING. In `crates/cloud/tests/message_model/`: after each step, the timeline's newest server event for a message agrees with `state_of`. Catches a writer added without a record. | Missing |

## Before you touch logging, error text or the message path, read this

- Log a message event with `zuse_message_trace::store::record_in` (server) or
  `line::emit` (elsewhere). Do not hand-write the field names.
- A new event or reason goes into `event.rs` or `code.rs` and its fixture.
  Never rename one.
- Never log or store message text, file names, URLs with a query, tokens or
  headers. Ids, sizes, counts and codes only. The bundle's guarantee
  (TRACE-5) rests on this for text logged outside quotes.
- A field a bundle should keep goes into `WORDS` or `NUMBERS` in `bundle.rs`.
  Do not add one that can hold a sentence, a path or a name.
- A sentence shown to a person keeps its code and the reference.
- When a failure took long to find, add a row above saying what was missing.

## Related

- [README](README.md), "Errors are logged where they happen; no catch-all messages".
- [silent-turn-failures.md](silent-turn-failures.md), [verification-gaps.md](verification-gaps.md).

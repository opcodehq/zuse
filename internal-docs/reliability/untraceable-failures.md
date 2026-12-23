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
  field names, one redactor.
- `zuse_rust_message_events` (0118): the durable timeline, kept 30 days.
- Server containers log to the host journal (1 GB, 14 days, enforced by
  journald), so a deploy no longer erases them.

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
| TRACE-5 | Nothing printed by the trace command or put in a diagnostics bundle holds a token, a signed URL, a connection string, message text, a file name or an email address. | `redact::tests::*`, `test_trace.Redaction` (one fixture) | Added |
| TRACE-6 | The trace command only reads: `docker logs`, `journalctl`, and SQL inside `BEGIN READ ONLY`; it never selects an envelope, ciphertext or actor; ids are checked before they reach a shell or a query. | `test_trace.Reads` | Added |
| TRACE-7 | Every event is a resting place or has a deadline after which the message is reported stuck. | `store::tests::every_event_is_either_a_resting_place_or_has_a_deadline`, `only_messages_sitting_where_none_should_are_stuck` | Added |
| TRACE-8 | Every user-visible failure on the message path ends with `(code) Reference: <ref>`. | MISSING. Per app: render each row of `fixtures/codes.json` for a failed and a held message and assert the code and `ref_of(messageId)` are in the visible text. Catches a sentence that drops its code (ZUSE-309). | Missing |
| TRACE-9 | Every transition writer records its event. | MISSING. In `crates/cloud/tests/message_model/`: after each step, the timeline's newest server event for a message agrees with `state_of`. Catches a writer added without a record. | Missing |

## Before you touch logging, error text or the message path, read this

- Log a message event with `zuse_message_trace::store::record_in` (server) or
  `line::emit` (elsewhere). Do not hand-write the field names.
- A new event or reason goes into `event.rs` or `code.rs` and its fixture.
  Never rename one.
- Never log or store message text, file names, URLs with a query, tokens or
  headers. Ids, sizes, counts and codes only.
- A sentence shown to a person keeps its code and the reference.
- When a failure took long to find, add a row above saying what was missing.

## Related

- [README](README.md), "Errors are logged where they happen; no catch-all messages".
- [silent-turn-failures.md](silent-turn-failures.md), [verification-gaps.md](verification-gaps.md).

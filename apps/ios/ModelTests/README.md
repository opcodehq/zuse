# Model tests

`ZuseMacModelTests` runs the app's own `WorkspaceModel` on a Mac against a cloud that answers from the tests.

## Sender suite (`SenderSuiteTests`)

Runs every scenario of `crates/protocol/fixtures/messages/sender-suite` (tag `simple-contract-2`, fetched by
`scripts/contract.sh`) against the real `fake-messages` server (built by `scripts/fake-messages.sh`), and each
scenario with `killAtEachStep` once more per step with the app ended and launched again there. A launch opens no
chat: what was saved goes out by itself.

Rules the suite holds the outbox to:

- Only a row's own receipt or refusal settles it. Nothing is read before a send and no records read takes a row
  away; the server takes an id once, so sending the same bytes again is safe, and the next message of a chat never
  goes before the one ahead of it had its answer.
- Remove is a cancel that discards; taking a message back to write it again is a cancel that returns its text and
  files. Which of the two is saved on the row before the server is asked.

What is the driver's own, because a phone has no such step after Send:

- Files. A phone uploads a file to the chat's computer when it is attached, so the driver does the scenario's
  `PUT /uploads/{name}` before Send (again while it fails) and the message names the file's path.
- The edit in `stale-edit-is-refused`. Phones have no edit of a waiting message; the driver sends that act itself
  and the scenario checks only that the app's message is left as it was.

`ZUSE_SENDER_SUITE_REPEATS` (passed to the tests as `TEST_RUNNER_ZUSE_SENDER_SUITE_REPEATS`) runs the whole suite
that many times in one test and prints failures per scenario.

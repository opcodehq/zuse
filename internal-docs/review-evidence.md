# Evidence and review order

Two things help a person check an agent's work: what the finished turn ran, and which changed files to read first. The engine decides both. The clients only draw them.

## Evidence under a finished turn

`GetTurnEvidence {chatId, entryIds}` returns one `TurnEvidence` per reply that ends a finished turn. Replies in the middle of a turn, turns still running and turns with nothing to show have none. The types are in `crates/protocol/src/turn_evidence.rs`.

`crates/engine/src/turn_evidence.rs` reads the turn's stored tool calls and their output. The agent is never asked, and a reply that says "tests passed" counts for nothing.

- **Which commands count.** `commands.rs` sorts each shell command into tests, other commands and lookups. Lookups only read (`ls`, `rg`, `git diff`) and are left out of the list.
- **Repeats.** Running a command again replaces the earlier run, so a turn that broke a test and fixed it reports the passing run and how many times it ran. A wider test run also replaces a narrower one in the same folder. A narrower one never replaces a wider one, and a run that says nothing about its tests never replaces a failure.
- **How it ended.** The exit code comes from the agent's CLI when it reports one. Otherwise only passed or failed is shown.
- **When the exit code is not the test runner's.** In `npm test | tail -5` or `npm test; echo done` the exit code belongs to the other command. Then only the printed summary counts: failures in it are failures, passes are passes, and without one the outcome is `testsUnknown`, shown as "Test result unknown".
- **Counts.** `counts.rs` reads the summary that a known test runner prints. Without one the run keeps its status and shows no counts. To support another runner, add its summary line and a case to `each_runner_summary_is_read`.
- **Zero tests.** A run that found no tests to run is never shown as passed. It says "No tests ran".
- **Nothing ran.** When files changed and no command ran, the outcome is `nothingRan` and the clients say "No tests or commands ran". If a subagent's transcript could not be read, the outcome is `unknown` and nothing is claimed.
- **Images.** Pictures returned by a successful tool call are stored as attachments and marked `capture`. They sit in the thumbnail strip under the reply, also while the turn runs. What the tool was pointed at is not stored with the transcript, so the clients number them: "Screenshot 1", "Screenshot 2". A picture that can't be stored is left out and doesn't change the tool's result.
- **Asking again.** A message sent mid-turn makes a finished reply the first half of a longer turn. Clients therefore ask again when what follows a reply changes, and drop late answers. While the chat has a turn in flight the engine gives no evidence for a reply that turn continues.

The tests read `crates/engine/src/turn_evidence/fixtures/transcript.json`, a transcript in the stored format. The failing test output in it was recorded from a real run. The rest was written by hand.

## Review order

`crates/engine/src/review_order.rs` ranks a change's files:

1. Files with open review comments.
2. Hand-written code.
3. Tests.
4. Configuration, including `CMakeLists.txt` and `requirements.txt`.
5. Documentation and assets.
6. Lockfiles, generated files, snapshots and vendored code. These start folded.

Within a group, more added lines and more added or removed definitions come first. Removed lines weigh a third as much. A file is generated if its path says so, or if its first lines carry a "generated" notice.

The Changes panel gets the rank with each file, as `DiffFileSummary.review`. It knows nothing about review comments, so that first step applies only to pull requests. Those use `GetChangeRequestReviewOrder {url, headRefOid, baseRefOid}`, a separate method because hosted pull request reads reject fields they don't know.

Importance is the default order. The choice is one preference for both lists: `diffOrder` in the web client and `diff_by_path` in the desktop client. The control is one toggle, "Most important first", in every place. It is hidden when the engine sent no ranks, as an older one does. The diff of a single commit in a pull request stays in path order.

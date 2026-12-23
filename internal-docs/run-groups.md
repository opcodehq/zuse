# Run groups

A run group sends one prompt to two to five models at once. Each gets its own
chat and its own worktree from the same commit, so the results can be compared
and one kept.

## Using it

1. In a new chat on a Git project, open the model picker and turn on **Send to
   several models**. Pick up to five. The composer button reads "3 models".
2. Send. The sidebar gets one row for the whole group, and the chat area shows
   the comparison.
3. Each model is listed with its status, time, cost when its usage has a price,
   changed files and last message. The tabs above open each model's chat, where
   follow-ups work as in any chat, and **Compare** comes back. **View changes**
   opens a model's diff against the group's commit. Usage, environment, terminal
   and panels belong to one chat, so the comparison hides them.
4. **Keep this one** makes that chat the thread and archives the others. **Keep
   none** archives all of them. When that would stop an agent still working,
   Zuse asks first. The kept chat opens at once while the others are archived.
   **Undo** in the notice brings the others back and reopens the comparison.
   Later, archived chats can be restored from **Archived chats**, where the model
   is named, as usual.

## Who owns what

The engine that hosts the project owns the group (`crates/engine/src/run_groups.rs`,
types in `crates/protocol/src/run_groups.rs`). Clients call four methods:

- `StartRunGroup` starts one. Group and chat ids come from the client, so a
  repeated request returns the group already started.
- `WatchRunGroups` streams every group with its candidates' results.
- `ResolveRunGroup` keeps one candidate, or none.
- `ReopenRunGroup` undoes that choice. It restores only the chats the choice
  archived.

An engine without these methods refuses the watch, and the picker then offers
one model as before.

## Candidates are ordinary chats

Account limits, retries after a limit resets, queues, permissions and restart
recovery apply to a candidate as they do to any chat. A candidate that hits a
limit, or whose agent can't start, shows as failed with the reason. The others
keep going.

Every candidate is a thread of its own, created the same way, so no model gets
different instructions or tools from the others. The first pick is the group's
lead: its chat is the sidebar row. While the group is open, clients leave the
other candidates out of thread lists (`listed_under`) and show their working and
needs-input state on that row. If the lead is deleted or archived, the next
candidate takes its place, and the last one left becomes an ordinary thread.
Archiving the row, from any of its conversations, is the same as keeping none.

Two things follow. Each candidate sends its own completion alert. A client that
does not know run groups lists the candidates as separate threads.

After a choice the engine keeps publishing the group without its prompt and
messages, so clients can still name the model of an archived or restored
candidate.

## The shared commit

The commit is resolved once, before any chat exists: the base picked for a new
worktree in the desktop app, else the commit the project folder is on.
Uncommitted changes in the project folder are not part of it.

## Restarts

The group is written to `run-groups.json` in the engine's store before its first
chat. Chat, message and command ids are fixed by then. After a restart the
engine:

- finishes a launch that was cut short, without sending a message twice,
- finishes archiving after a choice that was cut short,
- keeps the results it had already recorded.

## Limits

- New chats only, in a Git project on the connected computer. Cloud computers
  and projects on another computer still take one model.
- The same model can be picked twice only through two different accounts.
- Nothing checks account limits before sending.

## Tests

- `crates/engine/tests/run_groups.rs`: one shared commit, a failing candidate,
  follow-ups, keeping one and restoring another, undoing a choice, archiving
  the row from any of its conversations, deleting candidates, and restarts
  during a launch and a choice.
- `apps/web-solid/src/features/run-groups/model.test.ts`: picks and the warning
  before a choice.
- `apps/web-solid/e2e/capture-best-of-n.mjs`: the whole flow in a browser
  against a real engine with a fixture agent.

# Review loop

One model writes, another reviews the change, and the writer addresses the
review. The loop is per chat, off by default, and owned by the engine that hosts
the chat; clients only show it and send requests.

Code: `crates/engine/src/review_loop.rs` (service), `review_loop/machine.rs`
(states), `review_loop/prompt.rs` (what each agent is told, and how a review is
read back), `crates/protocol/src/review_loop.rs` (wire types and row text).

## What happens

1. A turn in the chat finishes. If it was interrupted, failed, or changed no
   files, nothing happens.
2. The engine opens a conversation named Review in the same thread (once per
   chat, reused for every round) and sends it the person's request, the writer's
   reply and that turn's diff.
3. The reviewer lists findings as `[Blocking]` or `[Note]` lines and ends with a
   verdict. An answer with neither counts as a failed review, never as a clean
   one.
4. Blocking findings go to the writer as a message, as soon as its chat is free
   and no other conversation works in the checkout. Its next turn is reviewed the
   same way.
5. The loop ends when nothing blocks, when the round limit is reached (2 by
   default, 5 at most), or when the writer's answer changed nothing.

Notes never keep the loop going. When the loop ends with findings left, they are
kept for the writer and reach it with the person's next message. The same goes
for findings that were still waiting when the person wrote or stopped the loop.

## States

| Stage | Waiting for |
| --- | --- |
| Idle | the writer's next finished turn |
| Checking | that turn's diff |
| Reviewing | the reviewer's turn |
| Returning | the writer's chat to be free, to send the findings |
| Fixing | the writer's answer to the findings |

`machine::step` is a pure function from stage, round and event to the next stage
and one action. Everything with an effect lives in the service.

The service wakes on changes to sessions, to the chats a loop waits on, and to
the loops themselves; it has no poll. While the turn it waits for runs it reads no
transcript. Timers exist only for the two waits below and for findings a free chat
did not take. Each chat has its own lock, so a slow step holds up no other chat.

- **Stop** (the chip's menu, or stopping the reviewer or the fix turn) ends the
  current cycle and leaves the loop on. Turning the loop off also stops it.
- **A message from the person** always wins. The running review is interrupted,
  its row says so, and the turn that message starts is reviewed from round 1. A
  message still in the queue holds the loop back.

## Restarts

`review-loops.sqlite` in the profile holds each chat's settings, stage, round and
the exact command it last sent. Message ids are derived from the chat, turn and
round, so sending one again after a crash has no second effect. A turn that was
cut short is given ten seconds to resume by the engine's own recovery; after that
the review is started again. A fix that was cut short ends the loop instead. A turn
that is nowhere to be found is given up after a minute. `Checking` is a stage of its own so that a restart
between the turn and the review reads the diff again.

## Permissions

The reviewer runs in plan mode at Ask for approval, whatever the chat has. Agents
without a plan mode (Pi, Muse) can't review. The writer's fix turn uses the
chat's own model and settings, but like other turns the engine starts it never
runs with Full access, so it may ask for approval.

## Choosing the reviewer

A chat names an agent and model, or leaves it on Automatic: another enabled agent
if the computer has one, otherwise another model of the writer's agent. Automatic
checks that an agent is installed and enabled, not that it is signed in; a review
that can't run says why in its row.

The default in Settings → Default models applies to chats created after it was
set. Chats started by an automation don't take it.

## Reviewer conversations

The message that starts a review carries `MessageSource::Review` with `toReviewer`.
`zuse_model::plan_awaiting_review` uses it: the reviewer is in plan mode only to
keep it read-only, so no client offers to approve its answer as a plan.

A loop's record is removed with its chat. `WatchReviewLoops` lists the loops that
are on; a chat missing from it has none.

## Transcript

Each round is one `review` part in a system entry of the writer's chat, updated in
place. It says findings were sent only once they were. `ReviewRound::summary` is its text; the web client repeats the same words
in `apps/web-solid/src/features/review-loop/model.ts`.

## Limits

- Not available in cloud chats, side chats, Intern chats, the reviewer's own
  conversation, or a folder that isn't a Git project.
- The diff is the turn's. When several queued messages run back to back, only the
  last one's change is reviewed, and another conversation editing the same
  checkout at the same time shows up in it.
- A diff over 48 KiB is cut; the reviewer reads the rest from the checkout.
- This does not review pull requests. See [pull-requests.md](pull-requests.md) and
  [zuse-review-integration.md](zuse-review-integration.md).

## Checks

```sh
cargo test -p zuse-engine --lib review_loop::
cd apps/web-solid && node e2e/capture-review-loop.mjs
```

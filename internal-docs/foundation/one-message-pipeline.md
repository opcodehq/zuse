# One message pipeline

One send path, one record per message, server-owned settings for cloud chats.

Status: approved 2026-12-22. **Phases 1 to 3 are implemented** (section 11 says where they differ from this
design); phases 4 to 7 are separate work. Nothing here has been driven in the real app.
Code references are to `main` at `d6f30a138` (0.29.3). Paths are under `crates/` unless they start
with another top-level directory. Issue: ZUSE-306. Related: ZUSE-303, 305, 307, 308.

Words used here:

- **Message**: something a person, or something acting for one, asks an agent to do. Not an
  internal control (Stop, an answer to a question, an edit of the queue).
- **Conversation**: one chat with one agent. A computer holds one or more.
- **Computer**: a machine that runs agents: this device, another device, or a cloud computer.
- **Runtime**: the program on a cloud computer. **Server**: the hosted control plane.
- **Settings**: harness, model, reasoning, model options, access, plan, payer.
- **Attempt**: one delivery of a message to a computer. A message normally has one.
- Module, interface, implementation, seam, adapter, depth, leverage and locality have their usual
  design meanings.
- `zapper` is the stored and wire name of an Intern. It does not change here.

## 0. Summary

```text
 composer   Intern panel   web clients   phones, chat apps, automations, threads, pull requests
    |            |             |                  |          |          |           |
    +------ submit (engine) ---+                  |          |          |           |
           |             |                        |          |          |           |
     local adapter   relayed adapter              |          |          |           |
           |             |                        |          |          |           |
           |             +------> accept_message (server, one function) <-----------+
           |                             |
           |                      message record  <---- conversation settings
           |                             |  held until the computer can take it; wakes it
           v                             v
   this device's ledger            computer's ledger
           |                             |
           +------> claim, start, finish (same engine code) ------> record facts
```

1. The stable id already exists. `message_id` is minted by the client and is the same in the
   queue, the execution row, the transcript and the computer's ledger. `command_id` is what
   changes. So `message_id` becomes the identity and `command_id` becomes an internal attempt id.
2. The one wire action already exists too. Chat apps, pull request mentions and thread reports
   send `Action::Queue` with an explicit wake. The desktop, web and phone apps use a second one
   (`Submit{Run}`) for a message that runs at once. They move to what the server's own callers use.
3. The queue row becomes the message record. No new table (section 3a).
4. Message state is computed from recorded facts by one function. It is never stored twice.
5. A conversation's settings are the ones the server already stores in the session's
   `metadata.config`. Today only a send writes them. A pick will write them too, with a revision.

## 1. Current state

### 1.1 What happens to a message, hop by hop

**A. Chat on this device**

| Hop | Where | State it keeps |
| --- | --- | --- |
| Plan run, queue or steer | `ui/src/composer/send_plan.rs:170` `plan` | none; already one decision |
| Build the run and call the engine | `ui/src/composer.rs` ~12270-12330, `QUEUE_COMMAND`, 30 s timeout | bubble in composer state |
| Queue behind a turn | `ui/src/composer.rs` ~12180, `QUEUE_MESSAGE` | row with text and files, **no settings** |
| Persist the command | `engine/src/doc_host.rs` command ledger in the chat document | `Pending` |
| Claim | `doc_host.rs:6408` `claim_command_execution` | in-memory set, then `sync/src/store.rs:598` `mark_processed` |
| Run | `doc_host.rs:6527` `execute` | `Outcome` (`engine/src/execution_progress.rs`) |
| After a crash | `doc_host.rs:6428` `reject_consumed_pending` | "interrupted before completion" |

**B. Plain cloud chat**

| Hop | Where | State it keeps |
| --- | --- | --- |
| Build the request | `ui/src/composer/cloud.rs:516` `new_cloud_request`, hand-written JSON | fresh `commandId` and `messageId` |
| Upload files | `composer/cloud/{pre_upload,send_upload,reupload,launch_upload}.rs` | per-draft upload state |
| Send | `composer/cloud.rs:990` `dispatch_cloud_task`, with `queueWhileWaiting:true` | `Launch` fields: pending, admitted, outbox, unknown, runtime, refused, registering |
| Retry with no answer | `composer/cloud/outbox.rs:20-24`: 120 s, 60 s per attempt, 15 s backoff | `later` queue |
| Retry for an old server | `composer/cloud/runtime_update.rs:28-31`: polls 180 s or 30 min, resends under a **new** command id | its own state machine |
| Forward | `engine/src/cloud.rs:1680` `CLOUD_TASK_COMMAND`: any error is posted again once | none |

**C. Cloud Intern**

| Hop | Where | State it keeps |
| --- | --- | --- |
| Build the request | `ui/src/composer.rs` ~12066-12282, two typed builders | fresh `command_id`, earlier `message_id` |
| Send | `ui/src/cloud_delivery.rs:105` `send`: 60 s, 20 s per attempt, 5 s backoff | none after 60 s |
| Flag | does **not** send `queueWhileWaiting` | n/a |
| Queue verbs | `engine/src/cloud/task_commands.rs:819` `maybe_forward`, from legacy method shapes (`normalize`, `:283`) | mode cache, revision retry |

**D. Server callers.** Each builds `wire::Request` itself:

| Caller | Where |
| --- | --- |
| Chat app request | `cloud/src/slack/worker.rs:813`; older sealed form at `:881` |
| Chat app to an Intern | `cloud/src/slack/interns.rs:605` |
| Shared Intern bridge | `cloud/src/intern_chat/mod.rs:70` (message), `:178` (answer) |
| Pull requests | `cloud/src/github/native/pull_requests/worker.rs:316`, `worker/mentions.rs:245` |
| Thread reports | `cloud/src/runtime/intern_threads.rs:258` |
| Cloud orchestration | `cloud/src/runtime/cloud_orchestration.rs:221`, `:345` |
| First message of a computer | `cloud/src/runtime/task_commands/initial.rs:197` |

**E. Server and computer, for B, C and D**

| Hop | Where | What it records |
| --- | --- | --- |
| Admission | `cloud/src/runtime/task_commands/admission.rs:201`, `:324` | `_actions` row keyed by command id |
| Hold a run that must wait | `admission.rs:632` `queue_waiting_run_tx`, only when flagged or for a CLI update | `_queue` row |
| Seal | `admission.rs:788` `task_seal_submit_inner_tx` | mailbox envelope and `_execution` row |
| Promote | `task_commands/drain.rs:193` `promote_task_queue` | **new command id**, same message id |
| Lease | `cloud/src/runtime/mailbox.rs:336`, 30 s lease, 25 s long poll | mailbox state |
| Admit on the computer | `cloud-runtime/src/mailbox.rs:552`, `engine/src/doc_host.rs:5439` | receipt, progress row `starting` |
| Claim and run | `doc_host.rs:6408`, `:6527` | same code as A |
| Report | `cloud-runtime/src/task_progress.rs:407` | `task_commands/progress.rs:58` updates `_execution` |
| Show | `cloud/src/runtime/task_history.rs:586` `commandAdmissions` | app merges it with the transcript and its own bubbles |

**F. Other apps.** The diagnosis did not list these. Each has its own request builder, and three are
not Rust:

| App | Where | Differences |
| --- | --- | --- |
| Browser views in Rust | `viewport/src/cloud.rs`, `queue.rs`, `cloud/commands.rs` | through an engine |
| Web app | `apps/web-solid/src/features/composer/cloudSend.ts` | a typed form and the legacy shapes; queue does not wake |
| Android | `apps/android/core/.../MessageQueue.kt:83` | straight to the server; always `queueWhileWaiting`; queue **does** wake |
| iOS | `apps/ios/Sources/ZuseCore/{CloudTaskCommands,MessageQueue}.swift` | same as Android |
| Earlier phone app | `apps/mobile/src/rpc/actions.ts:448` | the older `messages.send` command, sealed by the client |

So a queued message wakes a sleeping computer from a phone and not from the desktop. The queue
builders in the web, Android and iOS apps have no `plan` and no payer. Android and iOS write a pick
to the computer's chat row (`setChatConfig`), never to the server.

### 1.2 How many ids, writers and clocks

- **Ids.** One message can have a queue id, a first command id, a promoted command id, a resend
  command id, and a new message id after a person presses Retry (`composer/cloud/unknown.rs`).
- **Writers of `_execution.state`**: admission insert, `dispatch.rs:26`, `:57`, `:60`,
  `progress.rs:169`, `interrupt.rs:41`, `lifecycle/backstop.rs:291`, `lifecycle/liveness.rs:106`.
- **Writers of `_queue.state`**: `queue.rs` (insert, `:240`, `:638`), `drain.rs:332`,
  `handoff.rs:317`, `:588`, `:612`.
- **Clocks on one send**: 20, 30, 60, 90, 120 and 180 s, 20 and 30 min, spread over the UI, plus
  the 20 s HTTP limit at `engine/src/cloud.rs:585` and the 30 s lease.

### 1.3 Where settings live today

| # | Store | Where |
| --- | --- | --- |
| 1 | Picker target, confirmed and pending | `ui/src/chat_configuration.rs` (local chats, Interns) |
| 2 | Cloud picks, per app process | `ui/src/pickers/cloud.rs:26` `CloudTaskChoices`, `:113` `TaskBinding` |
| 3 | Loaded config of the open cloud chat | `ui/src/shell/cloud_conversation.rs` ~1541-1575 |
| 4 | New-chat draft and saved defaults | `ui/src/pickers.rs:134`, composer defaults file |
| 5 | Chat row on this device | `engine/src/workspace_host.rs:1091`, `:1700`, `:1791` |
| 6 | Launch fields and per-computer policy | `request_config`, `zuse_rust_task_command_policies` |
| 7 | Session `metadata.config` | written at `admission.rs` ~1034-1061 by every sealed run |
| 8 | Queue row `runSelection` | `_queue.ciphertext` |
| 9 | Envelope and execution presentation | mailbox and `_execution` |
| 10 | Chat row on the computer | `cloud-runtime/src/engine/binding.rs:270` writes only access, model left stale on purpose |
| 11 | Intern's `coordinator_model` | copied from the pick at `engine/src/rpc.rs:1826-1846` |

The server's answer is already one function, `task_commands/sessions.rs:26` `session_config`
(ZAP-20): the latest admitted message's settings, else the launch settings. **A pick that is not
followed by a send is stored nowhere on the server.** ZUSE-307 (model
changes on a cloud chat, flows 12 and 16) sits on top of this gap.

### 1.4 Defects this shape produces, found while reading

1. **Plan mode is dropped for plain cloud chats.** `new_cloud_request` never writes `plan`.
   `RunSelection` has no such field, so held and queued runs drop it as well
   (`admission.rs:632-690`, `drain.rs:47`). Interns send it only on the direct run.
2. **The payer is lost on held runs** (`payer: None`, `admission.rs:662`) and is never set by the
   Intern composer's queue request.
3. **A queued Intern message does not wake its computer** (`PreserveSleep`). It waits, showing
   `QUEUE_COMPUTER_ASLEEP`, until something else wakes it.
4. **A wake that fails removes the message.** Waking happens in the admission transaction and its
   error rolls back the admission (`admission.rs`, "Explicit wake is handled only after").
5. **Only a flagged `Submit{Run}` is held.** Every other message sent while a computer is being
   recreated is refused, including the `Queue` requests chat apps send
   (`if recreating && !waiting_run`).
6. **A promoted queued message overwrites newer settings.** Promotion goes through the same
   sealing function, which writes `metadata.config`.
7. **Access is stored per computer.** Changing it in one conversation rewrites the computer's
   `runtime_mode` (`admission.rs:1397`), so another conversation can inherit it.
8. **Two pieces of the engine disagree about an Intern's access.** `rpc.rs:1787-1788` forces
   `WorkspaceWrite` with plan on. `interns/supervision.rs:361-362` forces `Auto` with plan off.
9. **A restart marks messages that never ran as unknown.** `dispatch.rs:18` fences every row that
   has a generation, including leased ones never started. The computer can already tell the
   difference (`doc_host.rs:5260` `mailbox_command_unclaimed`) but uses it only after an update
   swap (`cloud-runtime/src/mailbox.rs:488`, `task_progress.rs:618`).

### 1.5 Where the code contradicts the diagnosis or the direction

| Claim | What the code shows | Effect on the design |
| --- | --- | --- |
| The id changes on promotion | The **command** id changes. The message id is stable and unique per conversation in both tables. | No new id. |
| The server learns an Intern's conversation from the computer | Half true. The id is a pure function of the Intern id (`protocol/src/interns.rs:49`) and the server uses it in `sessions.rs:53`. Only the row is missing. | Insert the row at creation. |
| Conversation ids should be minted by the server | New plain conversations are minted by the client and registered up front (`Action::CreateSession`). That is idempotent and works before a reply arrives. | Ids are **registered** by the server at creation, not minted by it. |
| Every surface uses one engine-side module | Phones have no engine. They talk to the server, or to a computer over the paired channel. | The engine module serves desktop and web. Phones share the request builder and the server's record (4.5). |
| Settings travel with the message, so the computer needs nothing else | Intern introductions, wakes and scheduled runs are started by the computer. No message carries their settings. | Settings also need a push to the computer (4.7). |
| The app renders state from the server record only | Turns the computer starts have no server record, and reporting them would make a server round trip a condition of running. | The record covers messages. Computer-started turns stay transcript facts. |
| Record `started` durably before the first model request | Correct if "durably" means the computer's disk. Waiting for the server would stall turns during a deploy. | Durable on the computer first, reported after. |
| The server always holds | Correct for reasons about the computer. A request that is malformed, not permitted, or names an unknown model must still be refused at once. | Held and refused are separate lists (4.3). |
| Access is a setting like the others | Not for Interns: their access policy is forced (ZAP-5). | Access is read-only for an Intern conversation. |
| At-least-once delivery | True up to the claim. After it an agent may have changed files or sent something. | A started message never re-runs by itself. |

## 2. Rules the design must keep

- Released phone apps keep working too. They update through stores, so old ones last longest.
- The released desktop (0.29.3) and older runtimes keep working against the new server. The new
  desktop keeps working with old runtimes and with a rolled-back server.
- New behaviour is chosen by capability, never by comparing versions. Wire changes are additive.
- Stored and wire names keep their values. Applied migrations are never edited.
- File bytes never pass through the server or Postgres.
- Updates never block a message. A turn waiting for a person is not busy (UPD-10, UPD-19).
- No machine runs unnoticed. Waking follows an accepted message, once, not a timer.

## 3. Design it twice

### 3a. Where the message record lives

**Option A: the queue row becomes the record.** Every message gets a row in
`zuse_rust_task_command_queue`, including one that can run at once. If the conversation is free the
same transaction claims it and seals an attempt. `_execution` stays the row for the attempt.
New nullable columns hold the facts that are missing.

**Option B: a new table `zuse_rust_messages`**, keyed by workspace, conversation and message id,
with its own state column. Queue and execution become projections kept for old readers.

| | A: extend the queue row | B: new table |
| --- | --- | --- |
| Depth | Same interface either way: callers see `accept_message`, `act`, `messages`. | Same |
| Locality | One Rust module owns both tables. State is derived, so there is nothing to keep in step. | One module owns three representations until the last phase. A missed write is a wrong state on screen. |
| Migration risk | Nullable columns. No backfill. Unique message id already enforced. | Backfill of live rows, then two contraction migrations. |
| Rollback | The old server reads and advances the same rows. `claimed` and `queued` mean what they meant. | Messages held only in the new table are invisible to the old server: lost on rollback. Avoiding that means writing both. |
| Version skew | Old readers of the queue and `commandAdmissions` are served from the same rows. | Old readers need projections for the whole window. |
| Cost | Table name is historical. A second row for messages that run at once. | Clean name and one row in the end. |

**Recommendation: A.** The rollback column decides it. A deploy that has to be reversed must not
lose held messages, and B can only promise that by keeping two truths. B's one lasting advantage is
a tidy physical layout, and since both tables sit behind one module it can be done later without
touching a caller.

Making `_execution` the record was also considered and rejected. The old server's promotion inserts
an execution row with the same message id, so a held message stored there would fail the unique
index `zuse_rust_task_command_message_once` on every promotion after a rollback.

### 3b. Where a cloud conversation's settings live

**Option A: the server's session row is the truth.** A pick writes `metadata.config` and a new
revision column. The app shows its cached copy plus at most one pick not yet confirmed. The computer
receives settings with each message, and through its lease poll for the turns it starts itself.

**Option B: the computer's chat row is the truth.** A pick is a control in the mailbox, applied by
the computer in order. The server keeps the last value the computer reported plus picks in flight.
This keeps one mechanism for local and cloud chats, because both would write a chat row.

| | A: server row | B: computer row |
| --- | --- | --- |
| Works while asleep | Yes, one write | Only as "pending": the value is a prediction until the computer wakes |
| Depth | `get`, `pick`, `watch` | The same three, plus a pending state every caller must understand |
| Locality | One server function answers, as ZAP-20 already demands | Two answers, reconciled by the app: today's bug with a queue added |
| Order against messages | Message and pick are ordered by the same row lock | Ordered by the mailbox, but queued messages carry older settings and race |
| Migration risk | One integer column and two audit columns. Data already present. | New mailbox kind that old runtimes refuse (SKEW-13) |
| Version skew | Old runtimes work: each message already carries its settings | Old runtimes cannot apply the control |
| Offline reading on the desktop | Read from the cached conversation, as the transcript is | Same cache, but possibly behind the computer |
| Local chats | A different adapter from cloud | Same adapter |

**Recommendation: A.** B's advantage, sharing the local mechanism, is real but small: the shared part
is the picker's view of settings, and that is shared in A too (4.7).

## 4. Target

### 4.1 Message record

Table `zuse_rust_task_command_queue`. Existing columns keep their meaning:

| Column | Use in the record |
| --- | --- |
| `workspace_id, session_id, message_id` | Identity. Already unique. |
| `queue_id` | Equals `message_id` for new rows. Older rows keep theirs. |
| `actor_id, actor` | Sender |
| `ciphertext` | Sealed `Input`: text, file references, settings, source |
| `revision, position, hold_for_turn_end` | Order and compare-and-set for edits |
| `state` | `queued`, `claimed`, `deleted`, `carried` (handoff). Unchanged. |
| `claimed_command_id` | The current attempt |
| `edit_*` | Edit lease |
| `created_at` | Accepted at |

Migration `0116_message_record.sql`, all nullable or defaulted (0115 belongs to the computer
controller):

```sql
ALTER TABLE zuse_rust_task_command_queue
  ADD COLUMN IF NOT EXISTS held_reason text,
  ADD COLUMN IF NOT EXISTS origin text,              -- app | chat | thread | pull-request | launch
  ADD COLUMN IF NOT EXISTS attempt integer NOT NULL DEFAULT 1 CHECK (attempt > 0),
  ADD COLUMN IF NOT EXISTS retry_cause text,         -- why the attempt before this one ended
  ADD COLUMN IF NOT EXISTS cancelled_at bigint;
ALTER TABLE zuse_rust_task_command_execution
  ADD COLUMN IF NOT EXISTS delivered_at bigint,
  ADD COLUMN IF NOT EXISTS started_at bigint,
  ADD COLUMN IF NOT EXISTS finished_at bigint,
  ADD COLUMN IF NOT EXISTS notice_open boolean NOT NULL DEFAULT false; -- interrupted, not dismissed
```

- `held_reason` moves from the conversation (`_drains.last_error`) to the message. The old column is
  still written so 0.29.3 shows the same reason.
- `origin` has no `CHECK`, so a later value does not need a migration. Readers treat an unknown
  value as `app`.
- Column grants for the restricted role are needed, as in `0082_sender_usage.sql:15`.
- The queue trigger is recreated so it fires on insert or when revision, state, position, held
  reason or edit lease changes. A held message rechecked by a worker then sends no event.
- The deploy manifest and `infra/cloud/tests/database.py` list the migration.

`zuse_rust_task_command_execution` stays the attempt: state, turn id, error code, generation, disk,
usage attribution. `zuse_rust_mailbox_commands` stays pure transport. `_actions` keeps answering
repeats of a command id. `_drains` stays the worker's schedule and loses its role as a reason.

A message admitted by an older server has an execution row and no queue row. The read is a full
join on message id, so it still yields a record. No backfill.

### 4.2 State, and who may write each transition

State is a function of the row. It lives in one place, `cloud/src/runtime/messages/state.rs`:

```rust
/// The only place that says what state a message is in.
pub(super) fn state_of(message: Option<&QueueRow>, attempt: Option<&ExecutionRow>) -> MessageState;
```

| State | Facts | Shown as |
| --- | --- | --- |
| `accepted` | row exists, no held reason, attempt absent or never leased | sent |
| `held(reason)` | queue state `queued` with a reason | waiting, with one short reason |
| `delivered` | attempt acknowledged by the computer, not started | sent |
| `started` | attempt running, or waiting for a person (`waitingForPerson`) | working, or the question |
| `finished` | attempt completed | reply |
| `failed(code)` | attempt failed, or refused by the computer | reason and Retry |
| `cancelled` | deleted before it ran, or stopped | cancelled |
| `interrupted` | stored `outcome-unknown` | "This was interrupted" and Retry |

```text
 accepted --> held(reason) <--> accepted
    |              |
    |              +--------------> cancelled
    v
 delivered --> started --> finished | failed | cancelled | interrupted
    ^
    |  (computer restarted before the claim: same attempt, delivered again)
    +--
 failed | interrupted --retry--> accepted, attempt + 1
```

| Transition | Only writer | Replaces |
| --- | --- | --- |
| none to accepted | `accept_tx` | `task_command_submit_tx`, `queue_waiting_run_tx`, queue insert |
| accepted to held, and back | `promote_tx` | `drain.rs:289`, `last_error` writes, refusal codes |
| accepted to attempt sealed | `promote_tx` | `drain.rs:332`, direct seal in admission |
| to delivered | `delivered_tx`, from the acknowledgment | `Applied => return Ok(())` at `dispatch.rs:43` |
| to started and to an end | `report_tx`, from the computer | `progress.rs:169` |
| to interrupted or failed without a report | `lost_tx(cause)` | `dispatch.rs:26`, `:57`, `backstop.rs:291`, `liveness.rs:106` |
| to cancelled before a claim | `cancel_tx` | `interrupt.rs:41`, `dispatch.rs:60`, `queue.rs:240` |
| failed or interrupted to accepted | `retry_tx` | client minting a new message |

Liveness, the backstop, Stop and handoff call these functions. They no longer contain SQL that sets
a state. A lint in the style of `cloud/src/db/sql_names_lint.rs` fails when SQL that sets `state` on
either table appears outside `cloud/src/runtime/messages/`.

**Interrupted keeps the stored value.** The row is written as `outcome-unknown` with
`unknown_reviewed = true`. To an older server and to 0.29.3 that is an outcome already reviewed: it
does not block the conversation (`EXECUTION_GUARD` in `dispatch.rs:9` and the gate in
`admission.rs` ~1028 only stop on unreviewed rows). The review gate ends without a schema change.

**Retry keeps the message.** `retry_tx` raises `attempt` and seals a **new** execution row under the
command id `{message_id}:{attempt}`. The earlier row stays, with its `message_id` cleared, which the
partial unique index allows. It cannot be rewritten in place: its text is sealed with its command id
(`read.rs` `task_command_admissions_tx`) and it carries the sender's running time
(`billing/turn_attribution.rs:32`). A late report for it finds an ended row and changes nothing. The transcript already writes a person's message once per id
(`write_user_message`), so there is no second bubble. A runtime without the lifecycle capability
refuses a message id it has seen, so for those the server sends the retry under a new message id, as
apps do today.

### 4.3 Held or refused

| Held: accepted, waits, shows why | Refused: no record, answered at once |
| --- | --- |
| `computer-asleep`, `computer-waking` | malformed, or over a size or count limit |
| `computer-updating`, `agent-updating` | sender not allowed to use this computer |
| `computer-restarting`, `computer-recreating` | conversation archived, or belongs elsewhere |
| `computer-needs-attention` (setup failed, repair) | model, reasoning or option not offered |
| `turn-running`, `earlier-message` | an attachment that was never committed |
| `paused-by-person`, `being-edited` | a source label set by an app that may not set one |
| `moving-to-another-computer` | same id with different content |
| `plan-or-credits-needed`, `sender-access-changed` | no plan or credits at the moment of sending |

Credits and membership appear in both columns on purpose. At the moment of sending the person is
present and gets an answer. If they change while a message waits, it stays held with that reason.
Reasons are stored strings. Existing `QUEUE_*` codes are kept and mapped on the wire.

### 4.4 Wire

No new action is needed to send. Every client sends the existing one:

```jsonc
{ "commandId": "<message id>", "sessionId": "...", "wake": "explicit-resume",
  "action": { "type": "queue", "queueId": "<message id>", "messageId": "<message id>",
              "holdForTurnEnd": false,
              "input": { "text": "...", "attachments": [], "runSelection": { "...": "...", "plan": true } } } }
```

Additions in `protocol/src/cloud_task_commands.rs`:

| Addition | Kind | An old reader |
| --- | --- | --- |
| `RunSelection.plan: Option<bool>` | optional field | ignores it (struct is not strict); plan stays off, as today |
| `Action::Retry { message_id }` | new action | not sent unless the server says `messageRecordVersion >= 1` |
| `messages: [MessageRecord]` in the history read, beside `commandAdmissions` | optional field | ignores it |
| `messageRecordVersion: 1`, `conversationSettingsVersion: 1` in history metadata | optional fields | ignores them |
| `LeaseRequest.settingsAfter`, `LeasePage.settings`, `LeasePage.redeliverUnstarted` | optional fields | ignores them |

```rust
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageRecord {
    pub message_id: String,
    pub session_id: String,
    pub state: MessageState,             // unknown text reads as `Other`, shown as "sent"
    pub held_reason: Option<String>,
    pub outcome_code: Option<String>,    // a FailureClass where one applies, never provider text
    pub waiting_for_person: bool,
    pub attempt: u32,
    pub revision: i64,
    pub position: Option<i64>,           // set only while it can be moved or edited
    pub turn_id: Option<String>,
    pub accepted_at: i64,
    pub delivered_at: Option<i64>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub input: Input,
}
```

`ExecutionState` on the computer's report gains no value. `starting` keeps meaning admitted and
`running` means started, which is what they mean in practice (`task_progress.rs:187`, `:588`).
`ExecutionState` has no fallback for unknown text, so adding a value would break old readers.

Runtime capabilities: `rust-message-lifecycle-v1` (redelivers unstarted messages, accepts a second
attempt for one message id) and `rust-conversation-settings-v1` (reads `LeasePage.settings`).

### 4.5 Engine-side `submit` module

New module `engine/src/submit/`. The UI hands over a message and watches records. It never sees a
command id, a wake policy, a retry or a refusal code.

```rust
pub struct Submission {
    pub id: MessageId,                   // minted once, by the composer, before anything else
    pub conversation: ConversationRef,   // local, another device, or cloud
    pub text: String,
    pub files: Vec<FileRef>,             // already uploaded or on the computer; never bytes
    pub references: References,          // files, skills, annotations
    pub settings: Option<Settings>,      // what the composer showed; None = the conversation's own
    pub intent: Intent,                  // Run | Queue | JoinTurn
}

pub struct Submit { /* outbox, adapters, clock */ }

impl Submit {
    /// Saves the message on this device and returns. Sending continues by itself.
    pub fn send(&self, message: Submission) -> Result<Message, Refusal>;
    /// Retry, cancel, edit, move, send next, join the running turn.
    pub async fn act(&self, id: &MessageRef, verb: Verb) -> Result<Message, Refusal>;
    /// Every message of a conversation: server records and ones not sent yet, in order.
    pub fn watch(&self, conversation: &ConversationRef) -> impl Stream<Item = Vec<Message>>;
}

/// The seam. Two adapters.
trait Route {
    async fn submit(&self, message: &Submission) -> Result<Message, RouteError>;
    async fn act(&self, id: &MessageRef, verb: &Verb) -> Result<Message, RouteError>;
    fn watch(&self, conversation: &ConversationRef) -> BoxStream<'static, Vec<Message>>;
}
enum RouteError { NoAnswer, Refused(Refusal) }
```

Facts a caller must know, and there are no others:

- `send` with an id already used returns the existing message.
- `Refused` is final. `NoAnswer` is never shown until the budget in 4.8 ends.
- `Message` is a `MessageRecord`, or `sending` or `not-sent` while only this device has it.

What it hides: request building, one retry policy, the per-conversation order that `outbox.rs`
keeps in `later`, resolving a lost reply by sending the same id, the stale-revision retry
(`task_commands.rs:186`), and the outbox. The outbox is a table in the engine's document store, so a
message not yet confirmed survives quitting the app. Today it lives in a composer entity and does
not. The hosted engine has no local files (`cloud/hosted.rs:1`), so in a browser the outbox lasts as
long as the page's session.

`composer/send_plan.rs` stays as it is. It decides run, queue or steer and fills `intent`. The two
new RPC methods between UI and engine are `SubmitMessage` and `WatchMessages`; both ends ship
together. A device paired to another computer uses them only when that engine lists the methods,
otherwise the local adapter uses `QUEUE_COMMAND` and `QUEUE_MESSAGE` as today.

**Phones.** They have no engine, so the part they can share is smaller: the function that turns a
`Submission` into the request. It goes in `zuse-protocol` (`message_request(&Submission) -> Request`),
is used by the relayed adapter, and is exposed to both phone apps by `crates/mobile-bridge`, which
already shares connection decisions with them. Retry on a phone stays in the phone app, under the
same message id and the budgets in 4.11. Everything else they need is on the server: hold, wake,
order, retry of a failed message, and the record they render.

### 4.6 The two adapters

**Local.** Calls the document host directly: `queue_identified_command` with the message id. State
comes from the command ledger and `Outcome`:

| Outcome or fact | Record state |
| --- | --- |
| pending | `accepted` |
| `HeldUntilTurnEnd`, `HeldForAgentUpdate` | `held(turn-running)`, `held(agent-updating)` |
| `Applied` with a running turn | `started`, then the turn's end |
| `CancelledByStop`, `Expired`, `Superseded` | `cancelled` |
| `Rejected(why)` | `failed(class)` |
| consumed but never resolved | `interrupted` |

The local queue row gains the settings it was sent with, as the server's has. There is no server and
no account in this path.

**Relayed.** Posts the request in 4.4 through the engine's signed-in client and reads `messages`.
It runs in the desktop engine and in the hosted engine (`engine/src/cloud/hosted.rs`) that serves the
web clients, so `viewport` and `apps/web-solid` stop building requests. It is the only code that
knows about server versions:

- no `messageRecordVersion`: build records from `commandAdmissions` and the queue page; turn Retry
  into a new message; review an unknown outcome when the server demands it.
- That is one file, `submit/relayed/older_server.rs`, deleted in phase 7.

### 4.7 Conversation settings

**Where they live.** `metadata.config` in `zuse_rust_task_command_sessions` (sealed, already read by
`session_config`). Migration `0117_conversation_settings.sql` adds:

```sql
ALTER TABLE zuse_rust_task_command_sessions
  ADD COLUMN IF NOT EXISTS settings_revision bigint NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS settings_actor_id text,
  ADD COLUMN IF NOT EXISTS settings_updated_at bigint;
CREATE INDEX IF NOT EXISTS zuse_rust_task_command_sessions_settings
  ON zuse_rust_task_command_sessions (workspace_id, settings_revision);
```

`settings_revision` is taken from the computer's existing counter (`zuse_rust_mailboxes.revision`,
`mailbox.rs:807`), so one number orders every change on a computer and marks how far a runtime has read.

```rust
// server
pub async fn conversation_settings(&self, who: &Access, c: &ConversationRef) -> Result<SettingsView, ApiError>;
pub async fn pick(&self, who: &Access, c: &ConversationRef, patch: SettingsPatch, now: i64) -> Result<SettingsView, ApiError>;
// engine, used by every picker
pub fn watch_settings(&self, c: &ConversationRef) -> impl Stream<Item = SettingsView>;
pub fn pick(&self, c: &ConversationRef, patch: SettingsPatch);
```

`SettingsPatch` names only the fields that changed (`ChatConfigPatch` already has this shape), so two
people changing different things do not overwrite each other. `SettingsView` is the value, its
revision, whether a pick is unconfirmed, and which fields cannot be changed.

Rules:

1. **Latest pick or send wins.** A message carries the settings the composer showed. If they differ
   from the conversation's, accepting the message records them in the same transaction. A send
   therefore never depends on an earlier pick having arrived.
2. **Written at acceptance, never at promotion.** This removes defect 1.4.6.
3. **A message with no settings** (chat apps, automations, thread reports) uses the conversation's at
   promotion, and the resolved value is sealed into the attempt.
4. **A pick never wakes a computer** and never interrupts a turn.
5. **Access belongs to the conversation.** The policy's `runtime_mode` remains the launch default and
   is no longer rewritten by a message. A runtime without `rust-message-access-mode-v1` keeps the
   existing gate.
6. **Interns.** Access is fixed by the Intern policy and reported as not changeable. The two forced
   values in 1.4.8 become one function used by both callers.
7. The server checks a pick against the catalog the same way it checks a send, using
   `catalogs.rs` and `validation.rs`.

**Pushing to the computer.** The lease poll sends `settingsAfter`. The reply lists settings with a
higher revision. The runtime writes them to its chat row and, for an Intern's coordinator, applies
the existing `Configure` command so wakes, introductions and scheduled runs use them. The row on the
computer is a cache. A pick that arrives there directly (`setChatConfig` from a released phone or
desktop) is forwarded to the server as a pick instead of being kept only on the row; without that,
the next push would silently undo it. A sleeping computer gets the change on its first poll after
waking, before it leases a message. The runtime also applies settings before starting an Intern turn
by itself.

**How a pick flows**

| Surface | Path |
| --- | --- |
| Local chat, local Intern | engine, chat row compare-and-set, as today |
| Plain cloud chat | engine, server row, event to other devices, computer at its next poll |
| Cloud Intern, team Intern | the same path; the computer updates `coordinator_model` |
| New chat | draft only; becomes the conversation's settings when it is created |
| Phone, new | the server's pick endpoint |
| Phone, released | the computer's row, forwarded to the server by a new runtime |
| Offline desktop | cached value shown with the pick over it; one unconfirmed pick is kept and sent on reconnect, or carried by the next message |
| Chat app or automation | does not pick; reads the conversation's |

### 4.8 Conversation identity

- A plain conversation: `CreateSession`, or the computer's creation, inserts the row. Unchanged.
- An Intern's coordinator: `initial.rs` inserts the row for `first_coordinator_chat(intern)` in the
  creation transaction, with launch settings.
- A coordinator replaced on the computer (`engine/src/interns.rs:1563`, suffix `-n`): accepted on
  demand when the id has the coordinator form for this computer's own Intern.
- Threads a computer starts: still registered by the computer. They begin there. The endpoint
  remains, but no message a person sends waits for it, so `cloud_task_session_not_registered` and the
  retries for it (`cloud_delivery.rs:54`, `STILL_OPENING`) go away.

### 4.9 Server admission

One function for every sender, in `cloud/src/runtime/messages/`:

```rust
pub struct NewMessage {
    pub conversation: ConversationRef,
    pub id: String,
    pub input: Input,                    // text, file references, optional settings
    pub intent: Intent,
    pub origin: Origin,                  // App | Chat(MessageSource) | Automation | Thread | PullRequest | Launch
}

pub async fn accept_message(&self, sender: &Access, message: NewMessage, now: i64)
    -> Result<MessageRecord, ApiError>;
/// For callers already in a transaction: creation, thread reports.
pub async fn accept_message_tx(&self, tx: &mut Tx<'_>, row: &Value, sender: &Access, message: NewMessage, now: i64)
    -> Result<MessageRecord, ApiError>;
```

`Origin::Chat` can only be built by server code, which replaces the `Submit.slack` flag. Order inside:

1. Authorise the sender. Validate. Check plan and capacity for a person's message.
2. Return the existing record if this conversation has this message id with the same content digest.
3. Write the settings if they differ. Insert the message row.
4. `promote_tx`: if nothing holds it, seal the attempt now. Otherwise store the reason.
5. Ask for a wake **in a savepoint**. A failure is stored as `held(computer-needs-attention)` or the
   specific reason. The message stays.
6. Commit. Notify the lease poll and the apps.

`promote_tx` is the body of today's `promote_task_queue`, called here, by the drain worker, and when
an attempt ends or a computer becomes ready. A message to an idle, awake computer costs one
transaction, as now. It writes one more row; the queue trigger condition keeps it from adding an
event for a row that was never waiting.

Old endpoints become adapters over it:

| Old request | Becomes |
| --- | --- |
| `Submit{Run}`, with or without `queueWhileWaiting` | `accept_message`, intent `Run`. The reply keeps `waitingFor` and `queuedItemId`. |
| `Queue` | intent `Queue`; `holdForTurnEnd: false` means `Run` |
| `Submit{Steer}`, `SteerNow` | intent `JoinTurn`, falling back to a new turn as now |
| `ReviewUnknown` | succeeds without effect when nothing is unreviewed |
| `Edit`, `Move`, `Delete`, `SendNow`, edit leases | unchanged; the rules stay in `protocol/src/chat_queue.rs`, already deep |
| `RespondInput`, `Interrupt`, others | controls. Not messages, not records. |

### 4.10 What the computer promises

1. **Admit once.** By message id and attempt. Admission writes the receipt and `starting`, then
   acknowledges: that is `delivered`.
2. **Claim before running.** The claim is a committed row. Hosted runtimes already open the store
   with full sync (`engine/src/lib.rs:411`).
3. **Claim as late as possible.** Today the claim precedes worktree setup and other work that is
   already keyed by the command id. It moves to just before the agent is handed the prompt, so a crash
   during preparation is a redelivery, not an interruption.
4. **After any restart, sort by the claim.** Not claimed: run it. Claimed without an end: report
   `outcome-unknown`. This is the existing behaviour after an update swap, applied to every start on
   the same disk. `Start::Cold` and `Start::AfterUpdateSwap` stop differing here. A question waiting
   for a person is still carried (UPD-19).
5. **Never re-run a claimed message by itself.**
6. **Report every end.** The existing outbox does this; reports are repeated until acknowledged.

The server's part on a new generation:

| | Same disk, runtime has the capability | Same disk, older runtime | New disk |
| --- | --- | --- | --- |
| Never leased | stays accepted | stays accepted | stays accepted |
| Leased, no acknowledgment | leased again | interrupted | interrupted |
| Delivered, not started | kept; the computer reports | interrupted | interrupted |
| Started | the computer reports | interrupted | interrupted |

A new disk has no ledger, and a report of `started` may have been lost with it, so only a message
never leased is safe to send again.

The runtime redelivers after a cold start only when the server sets `redeliverUnstarted`. An older
server fences those rows itself and may already have offered Retry; without this check the message
could run twice.

### 4.11 One budget for every wait

`protocol/src/message_budget.rs`, used by the engine, the server and the runtime:

| Wait | Budget | When it ends |
| --- | --- | --- |
| One attempt to reach the server | 20 s | counts as no answer |
| Between attempts | 0.5 s doubling to 5 s; at once when the connection returns | next attempt |
| Unconfirmed while online | 60 s | shown as `not-sent`, with Retry under the same id |
| Unconfirmed while offline | none | stays `sending`; the clock runs only while online |
| Lease held by a computer | 30 s | leased again or interrupted, by 4.10 |
| Held, reason will clear by itself | none in the app; rechecked every 30 s and on every event | promoted |
| Computer waking | the lifecycle's own deadline | `held(computer-needs-attention)` |
| Started, no sign of life | 20 min (`lifecycle/liveness.rs:19`), heartbeat 60 s | `failed(stalled)` |
| Waiting for a person | none | not counted as busy |

Upload deadlines stay with the upload code: they measure bytes, not delivery. `CLOUD_CREATE_DEADLINE`
and `CLOUD_READY_DEADLINE` belong to creating a computer. The app has no timer for updates,
recreation or restarts, because those are held reasons.

### 4.12 History is always sendable

Today `harness/src/transport/request.rs:249` `body` both checks and encodes. Images became a note on
routes that cannot view them (SILENT-3, `:288`), but other items in saved history still fail the turn
and every later one: `unsupported_message_part` (`:335`, `:387`, `:484`, `:526`),
`unsupported_image` (`:60`, `:474`), `unsupported_image_tool_result` (`:524`),
`invalid_tool_call_history`, `invalid_tool_result_history`, `invalid_image`.

The seam is one step before encoding, in `harness/src/transport/history.rs`:

```rust
/// Saved history as this route can read it. Never fails. Saved history is not changed.
pub(super) fn sendable<'a>(messages: &'a [Message], route: &Route, model: &str) -> Cow<'a, [Message]>;
```

| Item | Becomes |
| --- | --- |
| Image on a route without images, or of an unreadable type | the existing note |
| Image inside a tool result on a chat-completions route | the note; its text is kept |
| Part of an unknown kind | "[A part of this message can't be shown to this model.]" |
| Tool call without a result (interrupted turn) | a result saying it was interrupted |
| Tool result without a call | plain text |
| Malformed tool call | plain text |
| Private reasoning from another route | dropped, as `native` does now |

`body` keeps failing for the **current request's** own settings (`unsupported_tools`,
`unsupported_reasoning`), because a person can fix those. The encoders take the result of `sendable`,
so a history error in an encoder is a bug, not a user outcome. Agents that keep their own history are
outside this seam: we send them only the new message.

## 5. What each phase deletes

Counts are whole files unless noted, measured with `wc -l` at `d6f30a138`. Partial counts are
estimates.

| Phase | Deleted | Lines |
| --- | --- | --- |
| 1 | `admission.rs` `queue_waiting_run_tx`, `waiting_run`, CLI-wait branch, recreating refusals; duplicated seal path in `drain.rs`; seven hand-built requests in server callers; state SQL outside the module | ~550 |
| 2 | `carried_across_swap` special case, cold quarantine branch in `cloud-runtime/src/mailbox.rs`, blanket fence for capable runtimes | ~250 |
| 3 | `runtime_mode` rewrite, settings write at promotion, coordinator model copy in `rpc.rs`, registration retry gate for coordinators | ~200 |
| 4 | `ui/src/cloud_delivery.rs` (330), `composer/cloud/outbox.rs` (537), `unknown.rs` (1,029), `waiting.rs` (478), `runtime_update.rs` (1,195), `wake.rs` (9), most of `refused.rs` (~450 of 593); send and dispatch in `composer/cloud.rs` (~900); cloud Intern branch in `composer.rs` (~220); request building in `viewport` (~150) | ~5,300 |
| 4b | builders in `cloudSend.ts` (~120 of 202), `MessageQueue.kt` (~70 of 205), the two Swift files (~80 of 202) | ~270 |
| 5 | `CloudTaskChoices` and `TaskBinding` in `pickers/cloud.rs` (~700 of 2,442), cloud half of `chat_configuration.rs` (~450 of 937), config merge in `cloud_conversation.rs` (~100) | ~1,250 |
| 6 | per-encoder history failures in `request.rs` | ~60 |
| 7 | `normalize` and legacy method shapes in `engine/src/cloud/task_commands.rs` (~500), `submit/relayed/older_server.rs` (~200), old server adapters, review gate, sealed `messages.send` path in `slack/worker.rs` (~90), `queueWhileWaiting` | ~1,100 |

About half of phase 4 is tests of the deleted code. They are replaced by tests at the `submit`
interface, not ported. The upload modules (2,255 lines) stay. They upload and commit files and then
hand over references; only their resend calls change.

## 6. Phases

One pull request, one commit per phase, in rollout order. Rollouts are still separate: server, then
runtime as a canary, then desktop, each checked with real usage before the next. Phase 7 cannot be in
the same pull request, because it waits for the support window.

**Phase 1. Server: one record, one admission.** (about +1,100 / -550)
- Migration 0116. `cloud/src/runtime/messages/` with the functions in 4.2 and 4.9.
- Old endpoints and all server callers go through `accept_message`. Lint for state writes.
- History read returns `messages` and `messageRecordVersion`.
- Wake in a savepoint. Interrupted written as reviewed. `RunSelection.plan`.
- Gate: none needed for behaviour behind old endpoints. `messageRecordVersion` announces reads.
- Rollback: redeploy the previous server. Rows stay valid. Held messages stay in the queue table.
- Ships alone: 0.29.3 stops losing messages when a wake fails or a computer is being recreated.

**Phase 2. Computer: delivered, claimed, redelivered.** (about +450 / -250)
- Late claim, one recovery rule, `rust-message-lifecycle-v1`, attempts per message id.
- Server: `redeliverUnstarted`, and the generation table in 4.10.
- Rollback: pin the previous runtime. The server returns to the "older runtime" column. The late
  claim uses the same ledger rows, so the previous runtime reads them.
- Ships alone: a restart no longer interrupts messages that never ran.

**Phase 3. Server and computer: settings and identity.** (about +650 / -200)
- Migration 0117. Read and pick endpoints. Settings event. Settings in the lease poll.
- Coordinator row at creation. `rust-conversation-settings-v1`.
- Rollback: the previous server reads the same `metadata.config`; its sends overwrite it, as today.
- Ships alone: a pick in 0.29.3 is still recorded only by sending, now without defect 1.4.6.

**Phase 4. Desktop: `submit`.** (about +1,900 / -5,300)
- Module, outbox table, both adapters, RPC methods. Composer, Intern panel and `viewport` cut over.
- Local queue rows carry settings. Bubbles render from `watch`.
- Rollback: previous desktop. It ignores the outbox table; a message still in it is sent when the
  newer version returns, or discarded by the person. The release notes must say so.

**Phase 4b. Web and phones.** (about +400 / -270)
- The web app calls `SubmitMessage` and `WatchMessages`. Phones use the shared builder, read
  `messages`, and pick through the server.
- Rollback: previous web build. A phone release cannot be recalled, so it ships after phase 4 has run
  in production, and it keeps the requests of today when the server lacks `messageRecordVersion`.

**Phase 5. Desktop: one settings store.** (about +500 / -1,250)
- `watch_settings` and `pick` with local and server adapters. Pickers read only from them.
- Rollback: previous desktop.

**Phase 6. History normalisation.** (about +250 / -60)
- Independent of the others and safe to ship first, since it needs only a runtime and desktop build.

**Phase 7. Remove the window.** (about -1,100, separate pull request)
- Phones decide the date. The adapters for their requests are the last to go.
- When the "cloud legacy path" log lines in `task_commands.rs`, and a new counter on each old server
  adapter, stay at zero for the agreed time.

## 7. Version skew

Runtime "old" means it lacks both new capabilities. Server "old" means a rollback, since the server
is deployed first.

| Desktop | Server | Runtime | What happens |
| --- | --- | --- | --- |
| old | old | old | Today. |
| old | old | new | The runtime ignores missing lease fields. No `redeliverUnstarted`, so it quarantines on a cold start as now. No change. |
| old | new | old | Old requests go through the adapters. Messages are held where they were refused, and appear in the queue the app already shows. A restart yields an interrupted message that does not block the chat. Picks are recorded by sending. |
| old | new | new | As above, and a restart redelivers what had not started. Intern wakes use the latest sent settings. |
| new | old | old | `Queue` with explicit wake is accepted by today's server. The first message may appear in the queued list for a moment, because promotion is a second transaction. Records are built from `commandAdmissions`. Picks are kept on the device and carried by the next message. Retry sends a new message. Plan is dropped, as today. While a computer is being recreated the server refuses; the app shows `not-sent` with Retry. |
| new | old | new | Same as the row above. The runtime behaves as in row 2. |
| new | new | old | Full record and settings. Messages carry their settings, so picks work for everything a person sends. **Limit:** turns an Intern starts by itself keep the previous model until the runtime updates, which happens in the background. A restart interrupts messages that were delivered but not started. Retry uses a new message id, chosen by the server. |
| new | new | new | Target. |

Released phones behave as the "old desktop" rows, with one difference: their picks go to the computer's
row, so with an old runtime they reach the server only when the next message is sent, as today.

Other mixes:

- **Two desktops on one account.** The old one edits the queue at a revision; the rules are shared,
  so the new one sees the change. A pick by the new one appears in the old one, which already prefers
  `registeredConversations` (`cloud_conversation.rs` ~1541).
- **Two servers during a deploy.** Both write the same rows. The old one leaves the new facts null;
  `state_of` works without them.
- **Paired devices.** The local adapter checks the other engine's method list.
- **Handoff.** `carried` rows and the handoff fence are unchanged. A carried message keeps its id.

## 8. Tests

### 8.1 Made impossible by the shape

| Failure | Invariants | Why it cannot be written |
| --- | --- | --- |
| Surfaces build different requests | ZAP-49, SLACK-13 | One builder and one `accept_message`. In Rust no other module can name the request type. The web app has no builder. Phones call the shared one, held by request fixtures rather than by the type system. |
| A send runs twice after a lost reply | SLACK-9, UPD-20 | The id is minted before the first attempt and no function takes a new one. |
| A message disappears while a computer updates or restarts | UPD-01, UPD-02, ZAP-41 | Those are held reasons. Refusal has no variant for them. |
| Two answers for a conversation's settings | ZAP-20, CONFIG-1 | One row, one read function. |
| A state changed from an unexpected place | UPD-21, ZAP-21 | Lint: no state SQL outside the module. |
| The queue acts on a stale revision | ZAP-46 | `act` takes a message, not a revision. |
| A message to a chat not registered yet | ZAP-49 (delivery half) | For every conversation a person can write to first, the row exists before an id is given out. |
| One old image or part stops a chat | SILENT-3 | `sendable` returns a value, not a `Result`. |

Still enforced by tests, not by shape: SENDER-1, 2, 3 and 7 (sender checks at admission and lease),
ZAP-5 (Intern access), ZAP-45 (internal deliveries hidden), UPD-19 (carried question), SLACK-24 (one
automatic retry), SKEW-12 and SKEW-13 (marked missing in the ledger; phases 2 and 3 add them, since
they add fields and an attempt that old runtimes must not receive).

### 8.2 Tests at each interface

- `state_of`: every combination of row facts gives exactly one state. Null new columns included.
- `messages` on Postgres: each transition, each illegal transition refused, two workers promoting at
  once, wake failure keeps the message, retry ignores a late report. Run as the restricted role.
- `submit` with an in-memory route and a fake clock: lost reply, offline then online, order kept,
  quit and reopen, refusal at once, same id twice.
- One contract suite run against both adapters. This is what proves local and cloud agree.
- Runtime: kill at each step between admission and the end, then restart. Assert one model request
  at most, and the state from 4.10.
- `sendable`: for each protocol, any generated history encodes without a history error.
- Phone tests on both platforms: the shared builder's output equals the Rust fixtures.
- Old-peer fixtures: 0.29.3 desktop, web, Android and iOS requests against the new server, and today's lease page in the new
  runtime.

### 8.3 Fast local stack

`scripts/fast-flows.sh` (PR #1235, not merged; flows 1 to 17 in
`scripts/acceptance/team-live/flows.py`). Each phase extends it. Numbers follow that branch.

| Phase | Existing flows that must pass | New flows |
| --- | --- | --- |
| 1 | 1, 2, 6, 10, 11, 17 | 18: send while asleep with the wake failing once; held with a reason, then runs once |
| 1 | | 19: send from a chat app while the computer is recreated; held, then answered once |
| 2 | 7, 14, 15 | 20: kill the runtime after delivery, before the claim; runs once, no prompt to review |
| 2 | | 21: kill it mid-turn; interrupted with Retry; Retry keeps one bubble |
| 3 | 12, 13, 16 | 22: pick while asleep, do not send, open on a second app: same pick; next Intern wake uses it |
| 4 | all | 23: restart the server between send and reply; one message, no visible reconnect |
| 4 | | 24: quit the app with an unsent message, reopen, it is sent once |
| 4 | | 25: plan mode on a cloud chat, direct and queued |
| 5 | 12, 13, 16 | 26: pick offline, reconnect, value confirmed |
| 6 | 2 | 27: switch a chat with an image and an interrupted tool call to a model with neither |

Fault switches needed: kill the runtime at a named step, fail one wake, drop one server reply,
restart the server, swap the runtime during delivery, replace the disk. The branch has a fault script
and a server restart. The named steps, the wake failure and the disk replacement are new.

### 8.4 Not covered by any of the above

The local stack has no provider machines, base images, signed runtime updates, real models or real
chat apps. Those need the everyday flows in the real app on staging, with screenshots, and again on
production after each rollout. The previous desktop release must be driven against the new server
before phase 1 ships, in particular an Intern send while its computer updates (section 10).

## 9. Decisions for the owner

**Decided 2026-12-22.** (1) Yes, everywhere, with no setting: capacity is checked first and a message
gets one wake. (2) An interrupted turn is retried up to three times as a continuation that says it
was cut off, then shows Retry (phase 2; phase 1 reserves `attempt` and `retry_cause`). (3) Yes. (4)
Yes, applied with the next message sent. (5) No. (6) One week. What follows is the question as asked.

1. **Does a queued message wake a sleeping computer?** Recommend yes. Today it does from a phone, and
   not from the desktop or web, where it waits until something else wakes the computer. With yes, every message you send gets an answer. It
   costs computer time for a message you may have meant for later.
2. **What happens to a turn the computer was running when it died?** Recommend showing "This was
   interrupted" with Retry, and never repeating it automatically, because it may already have changed
   files or sent something. Requests from chat apps keep their one automatic retry.
3. **Does the "check this message first" prompt go away?** Recommend yes. Today an unknown outcome
   blocks the chat until it is reviewed. The chat would keep going and the interrupted message would
   keep its Retry.
4. **In a shared chat, is the model choice shared?** Recommend yes: one setting per conversation, and
   everyone sees who changed it last. The alternative, one choice per person, means the same chat
   changes model depending on who writes, and gives an Intern's own turns no clear answer.
5. **Do messages already queued follow a later model change?** Recommend no: each runs with what was
   shown when it was sent. A person can edit a queued message to change it.
6. **How long do we support older apps?** Recommend until no request has used an old path for 30
   days, and at least two desktop releases. After that an older app is asked to update when it sends.
   Phones will set the date, because people update them last.

## 10. Risks and what could not be determined

**Risks**

- **The late claim is the most delicate change.** Moved too late, a crash after the agent has the
  prompt would run it twice. It must commit before the prompt is handed over, on every harness path,
  including steer and an answer that starts a new turn.
- **A restored machine can have an older disk.** If a provider restores a snapshot taken before the
  claim, the ledger says "not claimed" for a message that ran. The disk identity must change on such
  a restore. Whether every provider adapter guarantees it was not checked.
- **More rows and one busier table.** Every message now writes a queue row. The row lock per
  conversation already exists, but admission latency must be measured on the staging database before
  phase 1 ships (`internal-docs/cloud-admission-latency.md` has the baseline).
- **Waking more often costs money.** Decision 1 removes a case where a computer stayed asleep. The
  capacity check runs before the wake, and one message asks for one wake.
- **`metadata.config` has two writers during the window**: a pick and an old app's send. The latest
  wins, which is what the rule says, but a person using both versions may see a pick undone.
- **Phase 4 is large.** About half of it is removal, and `viewport` and the Intern panel move in the
  same commit. If it must be split, move Interns first: they have the simpler path.

- **Forwarding a pick from the computer's row can loop.** The runtime must forward only a pick made by
  an app, never the write it made itself when the server pushed settings.

**Not determined**

- How 0.29.3 draws an Intern message that the new server holds instead of refusing. Plain chats turn
  the bubble into a queued row by design (`queue_waiting_run_tx`). The Intern composer does not send
  the flag, so this has not happened to it. It needs the real 0.29.3 app against a phase 1 server.
- How often each old path is used in production. The log lines exist; no logs were read for this.
- Whether any runtime still in use predates server admission and needs the sealed `messages.send`
  path in `slack/worker.rs:881`.
- Whether every reader of sender usage accepts an ended attempt whose `message_id` was cleared by a
  retry. The write at `billing/turn_attribution.rs:32` needs the id only when the turn starts; the
  readers were not all checked. Phase 2 must check them before it adds retry.
- Whether every way a phone reaches a cloud computer passes through the runtime's `SetChatConfig`
  handler.
- Whether `apps/mobile` still has users. It sends `messages.send`, so phase 7 can remove that path only
  when it has none.
- PR #1235 is open. If its flow numbers or fault switches change, section 8.3 must follow.

## 11. Phase 1 as built

Where the code differs from sections 3 and 4, and why.

| Design | Built | Why |
| --- | --- | --- |
| The command id is always `{message_id}:{attempt}` | Only for an attempt the server seals itself (promotion, and retry in phase 2). A message sealed as it is accepted keeps the command id its app sent. | Released apps find their message in `commandAdmissions` by that id. |
| A message that must wait is decided by `promote_tx` inside `accept_tx` | `accept_tx` seals `Submit` at once or holds it. A `Queue` is promoted by the drain right after the commit, as before. | A queued message must be authorised again as its author, which reads the identity service and cannot run under the lock. |
| Interrupted is told apart by `unknown_reviewed = true` alone | Also `notice_open`. The old read answers `unknownReviewed: false` while it is set. | 0.29.3 offers Retry only while the row reads as not reviewed. An older server ignores the column and sees a reviewed row, so nothing blocks after a rollback. |
| `ReviewUnknown` succeeds when nothing is unreviewed | It succeeds for any command of the conversation; one the conversation never had is still not found. | An app that names a wrong command should hear so. |
| One wake for each message | A wake that could not start is asked for again by the drain, every 30 s, until one starts. After that the message never wakes the computer again. One that had no wake yet, because the computer was awake, is owed it when the computer is put to sleep by force. | Otherwise a message held by a failed wake waits for somebody else to wake the computer. |
| A queued message wakes a sleeping computer everywhere | Except one an ordinary agent on another computer sends without asking (`Origin::Thread`). | Only an Intern may wake a computer, and only its own threads (`cloud_orchestration_explicit_resume_unsupported`). That is an access rule, not a delivery one. |
| A model the computer does not offer is refused at once | Only when the message can be sent at once. One that is held is checked when it is promoted. | An update that holds the message may be what brings the model. |
| `automation` as an origin | Not written. | Automations start inside the computer and have no server admission. |
| Same message id, same content: the existing record | Built, also when it was edited since. The same id from another person or with other content is refused. | |
| A command id that was used for another request is a conflict | Not when the message landed: same id, sender and content is a success with the message's state, whichever action carries it (`submit`, `queue`, or an older app's run). | An app may send again after the server was upgraded or rolled back, and then writes another request. An older server still answers a conflict; the app looks the message up in the history before it calls it unsent. |
| A message to a new Intern waits for nothing | It is kept as `held(computer-starting)` until its computer registers the conversation. | The computer takes a message only with the exact start it gave the conversation. |

### 11.1 Phase 2 as built

| Design | Built | Why |
| --- | --- | --- |
| Late claim for every run | Only for runs the server admitted, just before the agent is called. | Local chats have no server record to redeliver from. |
| Redelivery is the computer's decision | After a restart the computer asks the server about everything left over before any of it may run, for up to 30 s, then gives it up as interrupted. | The server may have ended, retried or cancelled it meanwhile (MSG-10). |
| `redeliverUnstarted` from the server's first day | A computer's bootstrap is cached per start, so one that is already running learns it at its next start. Until then a crash interrupts as before. | |
| Automatic retry for every interrupted message | Not for one a chat app sent (the chat app asks again itself), one a person stopped, a goal, an agent's own failure, or a computer whose runtime lacks `rust-message-lifecycle-v1`. | Each would run something twice or against a person's decision. |
| Retry keeps the message id | On an older runtime the computer sees `{message_id}:{attempt}`; the server still has one record. | That runtime refuses a message id it has seen. |
| Files leave the server once the agent has them | They stay until the turn completed, was stopped, or its last attempt is dismissed, however long that takes. The seven days after an upload apply only to a file no message that is not over names (nobody sent it, or its message was cancelled). | A retry needs them. |
| | A runtime found gone when its computer is put to sleep counts as interrupted: it is retried with one wake, within the same three retries. | |

An automatic retry can repeat something the first attempt already did (a shell command, a deploy, a
post). The next attempt is told it was cut off and to check first; nothing enforces it.

### 11.2 Phase 3 as built

| Design | Built | Why |
| --- | --- | --- |
| `SettingsPatch` names single fields | `SettingsPick` groups the model with its reasoning, options and payer. Access and plan are separate. | A model's options mean nothing for another model. |
| The runtime applies settings before an Intern turn it starts itself | It applies them at its first poll after it starts or wakes, before that page's messages. A turn an Intern starts by itself in the moment before that poll still uses the old model. | Waiting for the server would let a deploy stall an Intern's own turn. |
| A pick made on the computer is forwarded | Also a change of the Intern's model on its page. It is tried for about a minute and not stored; if it never arrives, the next message carries the settings. | |
| Server settings win over the row | The computer reads all changed settings again when it starts. A pick that never reached the server is then undone. | One owner. |
| A coordinator replaced on the computer is accepted on demand | Still registered by its computer, which is awake when it makes one. The first coordinator is known from the launch, on demand rather than inserted at creation. | Same result for the person, without a row for an Intern nobody writes to. |
| Access is not changeable for an Intern | For its own conversations. A thread it started shows its access as changeable, and the computer still applies the Intern's policy. | As today; the picker's half belongs to phase 5. |

### 11.3 Turning a part off

`ZUSE_CLOUD_MESSAGES_OFF` on the server, a comma-separated list read at start. An unknown name stops
the start. Nothing stored changes its meaning. Off means what the server did before this change, with
one exception: the review of an unknown outcome is gone for good.

| Name | Off means |
| --- | --- |
| `records` | History carries no `messages`; apps use `commandAdmissions`. |
| `queued-wakes` | Only a `Queue` message, or a request that asks for it, wakes the computer. A wake that failed is not asked for again, and a forced sleep owes none. |
| `holds` | A message is kept when its computer can't wake, or a new Intern's conversation is not registered yet. While a computer updates, is recreated or restarts, only one sent to run at once is. While it needs repair, all are refused with the old codes. |
| `redelivery` | A restart interrupts messages no agent got. Computers learn it at their next start. |
| `retries` | An interrupted message is not retried, by itself or by a person; sending it again is a new message. Files leave the server once the agent has them. |
| `settings` | No settings endpoint or history field, computers get no changes, and a message's access mode is the whole computer's again. |

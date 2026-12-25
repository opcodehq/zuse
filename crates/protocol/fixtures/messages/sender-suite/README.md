# Sender suite

One set of scenarios for every sender of messages (desktop engine, web, iPhone, Android). A driver starts
`fake-messages` (`cargo run -p zuse-protocol --bin fake-messages -- --port 0`, it prints
`listening http://127.0.0.1:<port>`), runs each `*.json` here against its real outbox code and checks `expect`.
The contract is `crates/protocol/src/messages.rs`; the wire examples are in `../*.json`.

## A scenario

| Field | Meaning |
|---|---|
| `timing` | The driver sets the outbox's attempt timeout to `attemptMs` and its resend delays to `backoffMs` (the last one repeats). |
| `server` | Rules posted to `POST /__fake/script` as `{"rules": [...]}` before the first step (after `POST /__fake/reset`). |
| `client` | Steps, in order. |
| `expect` | Checked after the last step, polling for up to 10 s. |
| `killAtEachStep` | The driver also runs the scenario once per step with `kill` + `restart` inserted after that step; `expect` is the same (I11). |

Rules: `on` selects requests (`route` = `submit`, `act`, `read`, `upload`; optional `text` of the message, `verb`, upload `name`);
`nth` picks which matching requests (1 = first; absent = all); `do` is one of `apply-then-drop`, `drop`, `duplicate`,
`delay {ms}`, `status {status}`, `bare-404`, `garbage`, `refuse {reason}`, `hold {reason}`, `keep-settings {reason}`
(a submit is taken into the running turn without adopting the settings it names).

Steps:

| Step | The driver |
|---|---|
| `send {label, text, workspace?, session?, files?, intent?}` | hands the outbox a new message (defaults `ws-1`, `session-1`, `run`) and remembers `label` → the id the client minted. Each file is `bytes` bytes of anything, uploaded with `PUT /uploads/{name}`, which answers the `Asset` to put in `content.attachments`. |
| `act {label, verb, text?, toIndex?, stale?, discard?}` | does what the person would: `cancel` on a message still in the outbox is the outbox's own cancel. `stale` = send a `revision` one lower than the record's. `discard` = the person pressed Remove: the same `cancel` on the wire, but the client keeps no draft (cancel-to-edit, without `discard`, returns the draft). |
| `send-draft {label, of, text}` | sends the draft that message `of` became (after a cancel or a refusal) as a new message `label`: a new id, the text changed to `text`, the same files, which are not uploaded again. Afterwards `of` no longer has a draft; its expected end state still says what it was before this step. |
| `kill` / `restart` | drops the client without any shutdown code / builds it again from what it saved. |
| `offline` / `online` | makes every request fail before it leaves / lets them through. |
| `open-workspace {workspace}` | switches the open computer, as the person does. |
| `settle` | waits until no message sent so far is still in the outbox (each is a record or a draft). |
| `wait-requests {route, count}` | waits until `GET /__fake/log` shows at least `count` requests on `route`. |
| `advance {label, state}` | `POST /__fake/advance {workspace, session, messageId, state}`: the server moves the message on. |
| `script {server}` | replaces the rules. |

`expect`:

- `accepted`: labels of `log.accepted`. Order is checked per conversation only (`workspace` + `session`): lanes of different conversations are independent, so a driver compares, for each conversation, the labels of that conversation in `log.accepted` with those in `accepted`.
- `cancelledUnseen`: labels the server remembers as cancelled without ever having had the message.
- `states`: the server's state of a label.
- `client`: every label is `record` (shown from the records read, nothing left in the outbox or the composer),
  `draft` (its text and files are back in the composer of its conversation, nothing in the outbox), `discarded`
  (nothing in the outbox, no draft, not shown as a live message) or `sending`.
- `uploads` / `uploadsAtMost`: how often each file name was uploaded.
- `requestsExactly` / `requestsAtLeast`: requests seen per route.
- Always: `log.violations` is empty. The fake records one when a message is sent before the previous message of
  its conversation had an answer, and when an id is sent again with different bytes.

## Editing a waiting message

New clients do not take edit leases. `edit` and `move` are guarded by `revision` alone: the act names the record
revision the person saw and is refused with `message-changed` when the record changed since. The lease calls
(`BeginEdit`, `RenewEdit`, `CancelEdit`) exist only on the old route for the released desktop, until it is gone; a
client that holds a lease and then edits through the act route is refused by its own lease, so delete the lease
calls together with the old request builders.

While a released desktop holds a lease on a waiting message, a new client reads the record as any waiting record,
with `heldReason` `being-edited`. An act on it from a new client is never refused for the lease: the act is applied
and ends the lease, and the released desktop's own finish is then refused there. Taking the lease changed the record's
`revision`, so an `edit` or `move` that names an older one is refused with `message-changed` like any other.

## A message for the running turn that can't join it

`intent: "join-turn"` is never refused because it can't join. With attachments it runs as the next turn; so does one
sent when no turn runs or the turn changed. A record's `intent` says where the server placed the message, never
`join-turn`: `queue` while it waits behind a running turn or an earlier message (show an ordinary queue row, no
notice), `run` when it is simply next or has joined.

The act `join-turn` on a waiting message ("Send now") follows the same rule and is never refused because it can't join.
With no turn running the message runs, with its files and also while the queue is paused. When a turn runs that can't
take it, the receipt reads `held` / `turn-running`: it is the first of the waiting and runs next, and a paused queue
goes on. It never stops the running turn. `send-now` means the same; send `join-turn`.

## A message for the running turn that names settings the computer does not offer

The turn it joins keeps what it runs with, so a `join-turn` message that joins is taken whatever model or agent it
names. When the computer does not offer them, the conversation keeps its own settings (`Records.settings` does not
change), the message's record has no `input.runSelection`, and both its receipt and its record carry
`"settingsKept": "model-not-offered"` (a refusal reason word; show any other word the same way). A client shows that
the model was not available and which one was kept; it never swaps the composer's choice silently. When the message
does not join (no turn runs, the turn changed, it brings attachments) it would run with those settings, so it is
refused with that reason, as a `run` or `queue` message is.

## The id in the act path

`POST …/messages/{id}/act` takes the record's `messageId`. For a message an older app queued, whose record has a
different `queueId`, the path may name that `queueId` instead; the server looks for the message id first. The receipt
always carries the `messageId`.

## Files of a cancelled or refused message

A cancel does not release the files the server holds for the message, and a refusal never held them: they stay for as
long as an upload nobody sent does (7 days from the upload) and follow the next message that names them. A client
rebuilds the draft, with its files, from its own outbox row, or for a message another device sent from the record
(`GET …/messages?ids=<id>`: a cancelled record keeps its `input`). A draft sent after its files are gone is refused
with `file-missing` and stays a draft; the refusal's `missing` lists the asset ids that are gone.

A file that is gone is gone for good. An upload answered `launch_asset_released` is final too: the client uploads the
file again under a new asset id and never sends the old id again.

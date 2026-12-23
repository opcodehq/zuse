# One workspace binding, one uploader

Two rules that keep cloud computers reachable and attachments sendable. Both
come from ZUSE-309 (2026-12-22).

## The workspace binding is read at call time

The engine stamps each client with the workspace it was attached for and
refuses the stamp once another workspace opens. That guard is right: a view
left over from workspace A must not act in B. So a switch attaches a new
client, and anything that kept the old one is refused for good.

```text
workspace switch ─▶ AppState::set_engine ─▶ swaps the state's Controller
                                                 │
   cloud computers, chats, account routes, uploads, watches hold the Controller
                                                 └─▶ .client() per call: always current
```

- `AppState::set_engine` (`crates/ui/src/state/controller.rs`) is the only
  place an engine is installed.
- What outlives a switch holds a `Controller`. `engine()` and `client()` are
  for one operation; never store what they return.
- A long-lived subscription follows `Controller::changes()` and reopens on a
  swap.
- Cloud calls also carry `expectedAccountId` and `expectedOrganizationId`, so
  a call for the wrong workspace is still refused by the engine.
- `nothing_new_keeps_an_engine_past_a_workspace_switch` lists the types that
  may keep an engine in a field, each with its reason, and fails for a new one.

## A draft's file belongs to the draft until it is committed

```text
attached file (bytes stay with the draft)
  ─▶ staged (chunks in the engine that takes them)
       ─▶ committed (a path on a computer, or a stored file)
  staging missing or expired ─▶ staged again from the draft's bytes, once
```

- `crates/ui/src/uploads.rs` is the only desktop uploader. A `Policy` holds
  what differs between routes (chunk size, tries, timeouts, receipt); do not
  add a second chunk loop.
- Staging is a cache. Losing it (engine restart, expiry, workspace switch) is
  never an error the user sees while the draft has the bytes.
- One call's refusal never drops another call's staging. The engine forgets
  staged files only when the account or organization really changed.
- Bytes go straight to the computer while it is connected, else straight to
  object storage; an Intern's files never pass through the API server.

## A failed upload says why

`UploadError` is decided in one place, `UploadError::from_reply`, and carried
to the composer. "May be offline" is only for a dropped connection. Failures
that may pass (`passes()`) are retried with the message; a refusal is shown at
once in its own words. Errors cross connections as text, so the texts that mean
"staging is gone" are constants in `zuse_protocol::cloud_assets` and must keep
their values: released engines send them.

## The route is not the caller's choice

`uploads::to_cloud` picks it for a cloud computer: over the computer's
connection when the caller has a live one, else (or when that fails or stalls)
into object storage. `uploads::for_chat` does the same for whatever engine runs
a chat. Every storage upload is `directOnly`: a service that can't hand out
links refuses the file, it never receives the bytes.

Two uploads name a computer on purpose, because the file is no use anywhere
else: an edit to a message queued on it (`uploads::to_computer`), and files
picked in the setup view (`cloud_history/shared.rs`), whose guest page takes
paths only.

The engine's device-to-device push (`doc_host.rs` `push_attachments`) stays
apart. It runs without the app, on tokio, inside the durable queue: its retry
is the queue's, it reads committed files rather than a draft, and it drops
suspect peer links. The engine can't depend on the `ui` crate, and moving the
chunk loop below both would share about 40 lines. The rule is shared instead:
a peer that lost the chunks gets them again (`staging_missing`).

## Drafts on disk

`crates/ui/src/composer/draft_disk.rs`, kept the way the workspace snapshots
are (`workspace-switching.md`):

```text
<data dir>/drafts/<account>/<workspace>/<chat>/draft.json
                                              /<sha256>     a copy of a pasted file
```

- **Not an engine store.** A draft must be readable before an engine attaches,
  and the engine may be another computer that is asleep.
- **Files by path and hash.** Only bytes with no local file (a pasted image, a
  converted BMP) are copied. A file that is gone, changed or unreadable stays
  on the draft as missing, says why, and blocks the send until it is removed
  or attached again. Put back unchanged, it is found again.
- **Saved** half a second after typing rests, on a switch, on quit and when the
  window closes. A late save never overwrites a newer one.
- **Deleted** when the draft is emptied, its chat is deleted, or its send
  settles. A `DraftTake` alive means the send isn't settled: whoever keeps the
  message safe some other way drops the take or calls `settled()`.
- **Deleted too** when the account signs out or loses the workspace, like its
  snapshot.
- **Bounded:** 96 MB of copies per draft, 300 drafts, 512 MB, 30 days.
- A new chat has no lasting id. Its draft goes to the next new chat opened in
  that workspace, newest first, one each.

Not kept: review comments and context items staged on a draft, a queued
message's edit in progress, and picks in a chat that already exists on this
computer (those are saved with the chat).

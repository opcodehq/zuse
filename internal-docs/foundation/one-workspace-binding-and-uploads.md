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

## Not done yet

- Drafts live in memory. A file attached but not sent does not survive an app
  restart; keeping it means writing draft files to disk per account.
- Who picks the route is still spread over the composer's callers; see the PR
  for ZUSE-309.

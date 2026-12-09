# Native workspace runtime host

`NativeRuntimeHost` (`crates/engine/src/runtime_host.rs`) lets one engine keep
several workspaces open at once. Switching workspace changes what the app shows;
it never stops work running in the workspace you left.

## Profiles

Each opened workspace is a profile graph with its own stores, journal, sessions,
model and plugin bindings, and a private loopback IPC listener. Profiles are keyed
by membership, so being removed and invited back opens a new, empty profile. The
host keeps every opened profile until it shuts down. The device instance lock and
the signed-in account's actor authority are shared by all profiles in the process.

CLI agents get their profile's private listener, so an agent started in workspace
A keeps talking to A after the user switches to B.

Selecting a workspace checks membership first, builds the profile and its listener,
and only then makes it the foreground. Sign-out, switching account or a confirmed
loss of membership cancel that profile's work; switching workspace does not.

## Stale requests

`EngineInfo` returns a stable `profileId` and a binding
`workspace-runtime-binding:<uuid>` that changes on every switch. Native clients
send the binding they captured as `_zuseProfile` on each request, and the host
strips it before dispatch.

- Content requests with a missing or stale binding are rejected.
- Control requests (for example `SelectOrg`) are rejected if they carry a stale
  binding. Account and billing recovery work without one.
- A request already accepted finishes against the profile it captured; its late
  response is dropped by the client.

Drafts, navigation, panel and tab caches, and recent files are keyed by
`profileId`, so the same chat ID or path in another workspace can't show the
previous workspace's content. On a switch the shell closes private views and
dialogs and pauses simulator and browser viewers without stopping sessions. Open
file editors keep unsaved changes under their original profile and refuse to load
or save into another one.

The embedded browser's cookie store is also per profile, so each workspace keeps
its own browser logins. Preview proxy exceptions come only from the current
profile's preview snapshot (announced port plus exact hostname).

## Uploads

An upload is bound to the profile where the picker or paste started:

- Browser HTTP uploads send `x-zuse-profile`; the handler resolves the profile
  before reading the body and uses it for every chunk and the commit.
- Paired and account sockets first call `zuse.captureOperation` with
  `{ "profileBinding": "<uuid>" }` and wait for `captured: true`. That socket then
  accepts only upload chunk and commit calls.

Old bindings stay valid for uploads for fifteen minutes (at most 64 remembered), so
a picker that was already open can finish. Membership checks still apply.

## Remote connections

Browser, paired, account, LAN and relay connections follow the foreground profile
but keep the person they were opened by: Alice's pairing follows Alice's switches
and can't become Bob's when Bob signs in on the same machine. When the actor
changes, the WebSocket is closed with code 1008 and reason
`workspace_actor_changed`, and clients drop the old session before reconnecting.

## Losing access

`WatchWorkspaceContentAccess` reports `available`, `revoked` or `unknown` for the
foreground profile. A billing-only role, a confirmed 401/403, an actor change or a
membership mismatch means `revoked`: the app clears private views, drafts and
caches but keeps account, engine and billing controls. Network errors, 5xx and bad
responses mean `unknown`: cached content stays as it was, and a revocation can't be
undone except by a fresh `available`.

## Previews and OAuth

Each retained profile advertises its own preview proxy port. Preview streams check
the actor and the creator's membership and are cut when access is revoked.
Personal OAuth callbacks stay tied to the person and the device that asked for
them, across workspace switches. The older organization-wide preview coordinator
can't prove which person and device a peer is, so workspace profiles don't use its
project catalogs.

## Tests

```sh
cargo test -p zuse-engine runtime_host::tests::foreground_change_retains_execution_and_private_ipc_and_rejects_stale_content
cargo test -p zuse-engine account::tests::retained_workspace_views_keep_scope_and_share_only_actor_revocation
```

The first keeps a session running in A, switches to B, and checks that A's session
and private IPC still work, that old bindings and an old `SelectOrg` are rejected,
that overlapping chat IDs keep separate state, and that an upload started in A
lands in A.

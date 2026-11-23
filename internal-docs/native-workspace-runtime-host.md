# Native multi-profile runtime host

`NativeRuntimeHost` now owns one public device RPC authority and retains the
opened workspace runtime graphs. The device's instance lock is shared by those
graphs within the process; other processes remain excluded. Each graph keeps its
membership-specific stores, journal, sessions, model/plugin bindings and a private
loopback IPC listener. CLI agents receive that listener, so tools from an older
run continue to reach the older graph after foreground selection changes.

The General account's actor authority is shared, while each graph has an immutable
user/organization/membership account view. Changing foreground workspaces preserves the
actor cancellation token. Sign-out, account replacement and confirmed membership
revocation still cancel the affected execution. Private content RPCs continue to
validate current creator membership and content role.

Selection validates membership before preparing the destination graph. It publishes
the foreground only after the graph and private listener have assembled. Existing
graphs are reused by membership-qualified storage identity. A different membership
incarnation opens a separate profile. Opened graphs currently remain retained until
the host shuts down; foreground selection never drains an off-screen session.

## Request and view isolation

EngineInfo/LocalDevice return an opaque stable `profileId` and the capability
`workspace-runtime-binding:<UUID>`. A foreground selection rotates that UUID and
cancels the old foreground's content subscriptions. Native RpcClient captures the
binding at request construction and sends `_zuseProfile`; the host strips it before
method dispatch. Absent or stale bindings fail closed for private paths. A supplied
stale binding also fails on control changes, including queued SelectOrg calls.
Identity and billing recovery controls permit absent bindings. Identity status
subscriptions remain live so other viewports learn the new active workspace.

The router validates the generation and captures the graph under the same lock;
selection cannot retarget an accepted request to an overlapping resource ID in a
new profile. An already accepted operation completes against its captured graph,
while its stale response is rejected. The frontend replaces foreground views and
subscriptions without shutting down the host. Stable profile IDs namespace drafts
and navigation state; selection generations fence asynchronous replies.

Native embedded browser cookie stores use the immutable, membership-qualified
`EngineInfo.profile_id`, including for account workspaces whose execution mode is
`Local`. Switching account, workspace or membership incarnation therefore opens a
different cookie directory and WKWebsiteDataStore identity. Returning to the same
profile restores its own browser login state. The historical unselected local
profile keeps its existing device-local cookie directory. While the General
account receipt is unresolved, or a signed-in actor has no selected workspace,
the shell does not select a persistent browser cookie store.

The embedded browser derives preview proxy exceptions only from the current
profile's authenticated `PreviewSnapshot`: both the announced nonzero proxy port
and an exact catalogue hostname must match. WebKit CONNECT uses that announced
port, including ephemeral ports, instead of the historical fixed local port.
Arbitrary `.localhost` navigation cannot register a proxy domain. Reopening a
profile, changing its proxy port, or losing preview authority clears registered
proxy routing; the server still checks live service and actor/membership authority
for each connection. Plain local/development preview behavior retains its existing
port contract.

The headed bootstrap, headless daemon and standalone browser server all install
this host. Foreground reattachment retains the embedded host owner, including
aggregate checkpoint, update-quiescence and shutdown controls. Direct legacy
EngineRpc callers retain their active-session/restart guard; they do not receive
an implicit unsafe foreground router upgrade.

## HTTP uploads and remote gateway authority

The browser attachment POST carries `x-zuse-profile` captured when the picker or
paste operation starts. The HTTP handler resolves one original-profile service
before consuming the body; every chunk and the final commit use that service.
Native chunk/commit RPCs use the same captured binding. A switch cannot splice an
upload between two workspaces, and a late result cannot populate the new UI.

A paired/account upload socket starts with the transport method
`zuse.captureOperation`, passing `{ "profileBinding": "<captured UUID>" }`.
The acknowledgement must contain `captured: true` before sending bytes. That
connection then accepts upload chunk/commit operations only. It cannot become a
way to read content from a retired foreground. Pair/account authorization wrappers
remain around the captured service, preserving grant expiry and revocation checks.

Current foreground bindings remain usable while that workspace stays open.
Retired bindings have a fifteen-minute grace period, with at most 64 remembered
bindings, so an already-open picker can finish in its original workspace. Actor
and membership checks still apply; the grace period cannot restore a removed
member's access. Once it expires the user must choose the file again. Already
captured HTTP bodies remain tied to their original job and actor lifetime.

Browser, paired, account, LAN and relay listeners route user RPC through the
foreground host, while preserving the listener's original human actor authority.
A pairing owned by Alice can follow Alice's foreground workspace changes; it
cannot reconnect as Bob after Bob signs in on the same machine. Anonymous legacy
pairings are not silently adopted by a General account. New actors need their own
listener/pairing authority. Agent IPC remains bound to its original graph.

Actor cancellation closes the actual WebSocket transport with policy code 1008
and reason `workspace_actor_changed`, including managed and paired/session paths.
Clients discard the old actor's view/session before reconnecting; they cannot
resume an old actor's durable session against a new actor. Gateway identity
metadata also passes through that actor gate. HTTP attachment capture refuses
stale actor authority before accepting a body. File downloads, exports and other
private data use the canonical guarded RPC routes; the HTTP asset fallback serves
only the configured browser bundle.

## Preview and OAuth boundaries

Owned workspace previews use distinct advertised proxy ports, so retained A and
foreground B cannot compete for one fixed listener. Local HTTP/WebSocket and peer
connector streams have actor cancellation and fresh creator-membership checks;
revocation terminates their underlying I/O. Personal OAuth callback tunnels use
actor authority and their explicit requesting-device binding, preserving personal
connection ownership across workspace switches.

The legacy organization-only preview coordinator does not provide verifiable
human/device provenance for arbitrary project peers. Owned workspace profiles
therefore do not advertise or consume its project catalogs, and reject project
streams from such unverifiable peers. Its device-bound personal callback signaling
remains available. This is a deliberate privacy boundary, not qualification of
creator-private cross-device project previews through that legacy coordinator.
A signed personal-device preview grant is required before enabling that path.
Local previews and separately authorized private runtime gateways remain supported.

## Regression scenarios

```sh
cargo test -p zuse-engine runtime_host::tests::foreground_change_retains_execution_and_private_ipc_and_rejects_stale_content
cargo test -p zuse-engine account::tests::retained_workspace_views_keep_scope_and_share_only_actor_revocation
cargo test -p zuse-engine account::tests::default_bootstrap_retries_the_same_identity_without_selecting_or_moving_scope
```

The host fixture keeps a feed-driven harness running in A, changes foreground to
B under the shared device lock, verifies A's interrupt token remains live and A's
actual private IPC still returns A, rejects old/missing public bindings and an old
SelectOrg mutation, and uses overlapping chat IDs to check distinct stored state.
The account fixture checks frozen graph scopes and shared actor revocation. The
host fixture also captures an upload in A after foreground changes to B, writes
its bytes only to A, rejects non-upload methods on the captured socket, and checks
that a long-lived active binding does not expire. HTTP socket fixtures cover
switching after the first body chunk plus missing/stale capture rejection. Preview
fixtures cover distinct retained-profile ports and guarded I/O revocation.

## Default workspace bootstrap

One native General-account lifecycle task invokes the existing idempotent
`POST /v1/workspaces/default` after first sign-in and for restored accounts. The
server creates only when no memberships exist. Transient failures retry with the
same identity; completion is scoped to the current user. A server-confirmed single
native default is selected only while that actor still has no selection. Ordinary
existing memberships and ambiguous rosters require explicit choice. A late response
cannot overwrite a user's choice or cancel current execution. The host observes
selection/membership changes as well as actor changes, so the first new chat opens
under the default's authoritative creator binding. Loopback and host regressions
check stable retries, selection races, preserved lifetime and owned first-chat creation.

Full native/browser acceptance must additionally qualify real CLI reconnects,
account sign-out, membership revocation, authority-lease expiration, daemon
reattachment and process restart with multiple retained graphs. Source checks and
mock harness tests do not qualify those external lifecycle integrations.

## Native private presentation caches

The native shell's panel, tab and recent-file lookup keys include the opaque,
membership-qualified runtime `profileId`. Chat IDs passed to RPC remain unchanged.
An identical chat ID, path and execution device in another workspace cannot select
a cached simulator, file, browser, transcript surface or recent-file row from the
previous profile. Navigation histories are retained in separate profile bins.

On a profile transition, the shell retires non-file private views and pending
confirmation dialogs. It pauses simulator/phone viewers and closes browser views,
without invoking simulator shutdown, stopping sessions or shutting down the
retained engine graph. Membership reinvitation yields a different profile namespace.

File editors retain unsaved buffers under their original profile namespace. Each
surface captures an immutable profile affinity: its state observer, rendering and
loading refuse a foreign foreground profile, autosaves are canceled while hidden,
and file event handlers reject foreign-profile sources. File request contexts
also carry the profile identity; the transport refuses a mismatched engine and
context before making an RPC. Returning to the same original membership can
restore that editor; a new membership cannot relabel or reopen it. Late fork and
thread-creation replies are fenced to the original engine connection before
updating foreground state.

Confirmed content-role revocation also retires presentation even when the WorkOS
membership ID is unchanged (for example, member to billing). The independent
`WatchWorkspaceContentAccess` control stream remains available to that profile
and reports `available`, `revoked`, or `unknown`. A fresh billing-only role,
confirmed 401/403, actor change or membership-incarnation mismatch revokes content;
network failures, 5xx and malformed responses are unknown. Unknown preserves
previously authorized offline caches and cannot undo an earlier revocation.
Only a fresh available response restores content eligibility.

Native AppState clears private projections and active document/queue receivers
on confirmed revocation while retaining account, engine and billing controls.
A separate UI capability namespace retires panes and composer drafts; it does not
invent a different membership ID or alter the canonical profile binding. File
surfaces refuse the revoked foreground capability, and late watch replies cannot
repopulate its private caches. Existing execution admission remains responsible
for stopping execution when authority is revoked.

# Thread attention: Snooze, Settle and captain-only workers

Personal attention controls whether a conversation, Zapper captain or cloud
workspace asks for the user's attention. It is independent of execution, issue
state and archive: quiet targets keep running (agents, queues, supervision,
worktrees, terminals, reports), they only leave the sidebar and stop producing
human-facing alerts.

| Mode    | Sidebar | Alerts | Returns when |
|---------|---------|--------|--------------|
| Active  | shown   | normal | — |
| Snoozed | hidden  | silent | the UTC deadline passes (derived from the clock), explicit Reopen, or an accepted human message |
| Settled | hidden  | silent | explicit Reopen or an accepted human message |

Neither mode changes issue status, answers questions or acknowledges
decisions. Archive keeps its existing lifecycle and wins over attention;
explicit unarchive returns the thread's attention to Active.

## Targets and resolution

`crates/protocol/src/attention.rs` is the single resolver used by the engine,
native shell, viewport and (mirrored 1:1, with tests) the browser in
`apps/web-solid/src/core/attention-model.ts`.

- `thread { threadId }` — the root conversation. Every conversation tab
  (`Chat.thread_id`) shares it. Tabs are never targets; the engine rejects them.
- `zapper { homeDeviceId, zapperId }` — a captain. All coordinator
  conversations (current and `previousCoordinatorChats`) resolve to it, so the
  choice survives Fresh conversation. A quiet captain silences every member
  thread (current workers and finished threads still linked to its issues).
  The coordinator conversation is never a `thread` target. When the captain's
  home catalog is not in view, captains and workers resolve from trusted
  `ZapperBinding` rows (below), then from the stored captain policy matched by
  the `zapper-<id>-<n>` / legacy coordinator id on its home device. A
  coordinator-shaped id whose captain can't be identified has no target.
- `cloudWorkspace { workspaceId }` — a cloud catalog entry, including
  provisional cached rows. Never a synthetic local chat.

Root resolution follows `thread_id` only; worker and side-chat ancestry
(`parent_chat_id`) is a separate relation. Children inherit a parent's quiet
state. All walks are bounded (128 hops) and cycle-safe; a broken graph
resolves to "no target" and mutations on it are rejected.

`AttentionView` answers three questions:

- `sidebar_row` — may the chat take a row in sidebar routes (regular lists,
  pins, sections, projects, worker rows under a captain)? Search, deep links,
  the captain's Threads tab and detail views ignore it.
- `alerts` — the one human-alert gate. False for missing or archived chats
  (or tabs of an archived root), side chats, MCP-spawned children and voice
  orchestrators (in both modes, on native and browser alike — the browser
  previously only muted children's completions), Zapper workers in
  captain-only mode, and anything quiet.
- `alert_gate` — `alerts` plus two fingerprints of the attention inputs behind
  it (`policies`: consulted targets' policy ids, membership, worker mode;
  `generation`: the same plus each policy's time-derived quiet state) and
  `since`, the latest passed snooze deadline. Notification baselines use it
  (see Alerts).
- `quiet_source` — which explicit choice silences a chat (for labels and Reopen).

## Wire and storage

The policy is one atomic value, so mode and deadline can never disagree:

```json
{"mode":"active","changeId":"…"}
{"mode":"settled","changeId":"…"}
{"mode":"snoozed","changeId":"…","until":"2026-12-01T14:00:00Z"}
```

Unknown fields are rejected everywhere (`deny_unknown_fields`), including
`until` on active/settled. A missing policy means Active.

Each target is one row in the per-user registry (`reg1/<org>/<user>`):
`kind = "preferences"`, `id = "attention:" + canonical target JSON`, with a
single field `policy`. Field-level HLC LWW merges it as a unit. The worker
sidebar mode is row `preferences/workerSidebarMode`, field `mode`
(`captainOnly` default, `expanded`). Both live apart from chat/session rows,
so chat upserts, execution status and archive writes never touch them, and
pins readiness (`preferences/sidebarPins`) is independent: attention works
without anything ever being pinned.

Trusted conversation→Zapper links are rows `preferences/zapperBinding:<chatId>`
with one field `binding` = `{chatId, homeDeviceId, zapperId, role:
"captain"|"worker"}`. Only engines holding the authoritative records write
them: the captain's home for its coordinator conversations, workers and
issue-linked threads (`home_bindings`, refreshed from the authenticated Zapper
catalog), and a worker host for the revision-checked binding it was handed.
They are never inferred from id prefixes and never reuse `parentChatId`.
Deleting the conversation or the captain removes them.

Clients read everything from the existing `WatchSidebarPreferences` stream
(`SidebarPreferencesState.attention`, `.workerSidebarMode`, `.zapperBindings`);
there is no separate transport. Mutation replies carry the same state and
revision.

### Mutations (`Mutate`)

```json
{"op":"changeAttention","change":{"target":{…},"policy":{…},"expectedChangeId":"…" | null}}
{"op":"setWorkerSidebarMode","mode":"captainOnly" | "expanded"}
```

`expectedChangeId` is required (null = "I saw no policy"). The registry
(`crates/doc/src/registry/attention.rs`) applies a change only when:

1. the target and change id are valid (ids `[A-Za-z0-9_-]{1,128}`);
2. the identical policy is not already stored — if it is, the call is a no-op
   success (safe retry after an unknown outcome, even after the snooze expired);
3. the stored change id equals `expectedChangeId`, and the new change id was
   never used for different content — otherwise the stable error
   `capability error: attention.conflict` is returned;
4. a snooze deadline is in the future. There is no maximum; clients clamp
   each timer to at most 24 hours (`MAX_TIMER_DELAY`, below JavaScript's
   2^31−1 ms `setTimeout` limit and safe for `Instant` arithmetic) and re-arm
   from the persisted UTC deadline.

The write first observes the row's newest clock, so a causally later change
orders after values from devices whose wall clock runs ahead. Observed
conflicts are rejected; truly concurrent offline choices (each accepted
against its own replica) converge by HLC to exactly one of the two values.
A replayed request can never overwrite newer intent because its precondition
no longer holds.

The engine (`EngineRpc::change_attention`) also validates scope: thread
targets must be existing roots and not captain conversations; captains hosted
by this engine must exist; captains hosted elsewhere are identified by their
home device; a cloud workspace must appear in the signed-in
account/organization's catalog (its saved, provisional cache first, else a
fresh catalog read; no compute is started), and the scope is re-checked after
that await. Accepted writes publish the watch immediately and persist the
registry snapshot.

Agent credentials cannot change attention: session grants issued to agents
are limited to Zapper operations by `ControlCall`, and the Zuse MCP tools
expose no attention operation. The user's own control credential can.

### Reopen on human messages

The engine reopens a quiet target only after it durably accepted a person's
message:

- `QueueCommand` with `run`, `steer` or `chatCommand`, and `QueueMessage`;
- `ZapperCommand` `messageWorker` from the owner (not the coordinator);
- `CloudTaskCommand` submit/queue after the server confirmed durable admission.

The Zuse MCP server marks its sends `automated: true`; those, engine-queued
coordinator wakes, worker deliveries, drafts and failed sends never reopen.
Viewing a quiet thread (search, deep link, Needs-you card) never reopens it.
The reopen resolves the captain for coordinator conversations (from the local
Zapper store, or from the stored captain policy for captains hosted on another
device) and is persisted before returning.

### Cleanup

Deleting a chat or a space's chats deletes their thread policies and bindings;
deleting a Zapper deletes its captain policy and bindings. Nothing is written
for targets without a stored policy. Explicit unarchive resolves the stable
target (captain or thread root) at the workspace host and reopens it under the
same registry lock as a successful archived→active transition; no-op or failed
restores don't reopen.

## Clients

Both clients keep one timer for the nearest deadline (native
`Shell::schedule_attention_wake`, browser `attention.ts`), clamped as above,
which only redraws; focus, page wake and reconnect also refresh the clock.
Expiry never writes, so it cannot undo a later Settle or a replacement snooze,
and a returning thread appears quietly with its current status.

### Changes, unknown outcomes and Undo

Native and browser share one reducer, `attention::changes::ChangeQueue`
(mirrored in `attention-model.ts`). Per target at most one change is on the
wire; a choice made meanwhile becomes the single queued intent (a newer one
replaces it) and is what the UI shows. The queued intent is sent only against a
known base: the earlier change's id once confirmed, or its own `expected` if
definitively rejected; a conflict drops it. The base for a fresh change is the
stored (confirmed) policy, never the optimistic overlay.

A reply lost with its connection keeps the change pending and shown, with its
queued intent. A snapshot proves it applied only by containing its id;
absence or a different id proves nothing (the request may still be executing,
or the snapshot may be buffered or older than the change's base). So the next
snapshot either confirms it or re-sends the identical conditional request:
a duplicate of an applied change is acknowledged as a no-op, a stale base is
refused as a conflict, and that definitive reply decides it. Native keeps
awaiting slow replies (the 20 s mark only says "still confirming"); nothing is
abandoned or retried blindly, and no stale reply, timeout or reconnect can
undo newer intent.

Undo is a conditional change against exactly the version just written. It is
refused locally while a newer choice for the target is undecided or once the
stored version moved on, and the engine refuses it on another device's change.
An Undo offer and the custom-snooze dialog are bound to where they were made
(native runtime generation, browser connection/scope epoch) and are checked
before anything is sent.

### Scope

Native: account/organization runtime replacement (`runtime_generation`) resets
preferences, the change queue and readiness; replies, Undo and worker-mode
results from the old generation are ignored; the snooze dialog closes.

Browser: confirmed preferences, readiness and the watch subscription are bound
to (attachment, scope) by `features/sidebar/preferences-scope.ts`, where scope
is the transport target plus the signed-in account/organization from
`CloudAccountStatus` for this attachment (which may also change in place).
Every watch frame and mutation reply carries the token it started under; old
tokens are ignored before anything is accepted, so a late reply from a
previous scope can neither restore its policies nor shut out the new scope's
first low-revision snapshot. A scope switch clears confirmed state, resets the
queue, voids Undo and the dialog, and re-subscribes. A same-scope reconnect
keeps undecided changes and queued choices; the new attachment's first
snapshot confirms or re-sends them. Writes (attention, worker mode, pins) wait
until the binding's first snapshot arrived.

Controls: thread row menu and captain menu offer Reopen (when quiet), Snooze
1 hour, Snooze until tomorrow (9:00 local), Snooze until… (custom local date
and time, stored as UTC) and Settle. The captain menu (native) and the
sidebar view menu (browser) toggle worker visibility. The open conversation
shows "Settled" / "Snoozed until …" with Reopen in its title bar. Search keeps
quiet threads (Zapper captains and workers included, one row per thread root),
labelled with a subdued state beside the title that stays readable while long
titles truncate, and supports `is:settled`, `is:snoozed`, `is:quiet`,
`is:active` (and `is:archived` in the browser). Unprompted recents exclude
quiet threads.

With every captain quiet, the browser's Zappers list stays empty without the
"Create your first Zapper" prompt.

Pins and section membership/order are untouched while members are hidden; a
section emptied only by quiet members hides its heading (an empty section the
user just created still shows). Project metadata is untouched.

### Alerts

Every human output passes the gate: native session chimes and banners
(`shell.rs`), native pull-request CI alerts, viewport completion cues
(`crates/viewport/src/notifications.rs`), browser sounds and notifications
(`settings/alerts.ts`), sidebar indicators (rows are hidden) and the captain
mascot. Clients stay silent until this scope's attention state arrived.

All three session-cue surfaces use `notifications::NotificationBaselines`
(mirrored in the browser). The baseline always advances. A first sighting, a
suppressed observation, or any change of the alert gate seeds silently and
sets a per-conversation cutoff that never moves backwards. A later change
cues only if its event happened after the cutoff: a completion by its own
`lastCompletedTurnAt` (set atomically with the marker; `updatedAt` can't serve,
heartbeats refresh it), other transitions by the row's `updatedAt`, which only
proves events old. So a completion that happened while quiet stays silent even
when its frame arrives after the Reopen or expiry frame, and a genuine later
human completion still cues. Only a pure expiry (unchanged `policies`, quiet
at the last observation) may use the passed deadline as the cutoff, so an
unobserved expiry doesn't swallow events after it; any policy, membership or
mode change reseeds at the observation instead, so an old expired snooze on
another consulted target can never backdate the cutoff. The viewport also
re-observes cached sessions whenever preferences change. Comparisons span
host and client clocks; skew matters only within that margin of a cutoff.

Captain urgency comes only from human events: open decisions, needs-you
issues, the coordinator waiting on input, coordinator failures, and — in
captain-only mode — a worker's owner permission prompt. Ordinary worker
questions and completions go to the captain through supervision first.
Owner permission prompts appear in the captain's Needs-you card as the
worker's own request; Open shows the original prompt with its exact request
identity, never a model restatement or recommendation.

Routine coordinator turns the engine queued itself (activity wakes) never chime
on completion. Provenance is the engine's own record, computed from the
completed turn's actual `source_message_id` (updated on confirmed steer; the
wake's message id has a recorded turn summary), never from prompt wording. It
is stored on the session row as `lastCompletedTurnAutomatic`, together with
`lastCompletedTurnAt`, and both advance atomically with `lastCompletedTurn`
only when a turn completes (watchdog parking, persistent completion, final
runtime exit). They stay unchanged through Working rows, heartbeats, failures
and interruptions, and they round-trip through the registry, the legacy
workspace doc and raw snapshots. Questions and failures in those turns still
alert.

Expanded mode keeps the previous behavior (worker rows under the captain,
worker alerts and the old mascot rollup), except for explicitly quiet targets.

## Control surface and SDK

- Capability `thread-attention.v1` in engine/device capabilities and in
  `ControlInfo.capabilities`.
- `ControlInfo.schemas.AttentionChange` (JSON schema).
- `WatchSidebarPreferences` is part of the public control method list.
- `packages/sdk`: generated `AttentionTarget`, `AttentionPolicy`,
  `AttentionEntry`, `AttentionChange`, `WorkerSidebarMode`, `ZapperRole`,
  `ZapperBinding`, `ATTENTION_CAPABILITY`, and
  `client.attention.{watch, change, setWorkerSidebarMode}`.
- Clients that lack the capability get an honest "update this computer's Zuse"
  message, and no attention controls are shown.

## Coalescing

The registry's offline-queue coalescer never moves an op across an attention
or worker-mode write and never merges those writes, so whatever reads them
alongside session rows (push decisions) sees the same order as the unmerged
queue. Unrelated keepalives still fold.

## Not covered here

- Mobile: `crates/client` (`workspace/mod.rs`, `workspace/view.rs`) builds its
  lists from the registry's chats, sessions and pin/section preferences, but
  doesn't read `attention:` rows, `workerSidebarMode` or bindings. Mobile lists
  therefore still show quiet threads and worker threads. This checkout has no
  mobile push sender. Nothing claims mobile silence.
- The browser has no cloud workspace sidebar rows; cloud attention is native
  (sidebar rows, open cloud conversation label) plus the SDK.

## External release gate (backend)

This repository contains no registry room or push implementation
(`edge/src/registry-room.ts`, `edge/src/push-notify.ts` and
`edge/src/registry-core.ts` are referenced in comments but are not part of
this checkout). Before relying on attention for phones, the backend must:

1. Accept `preferences` rows whose id starts with `attention:` (field
   `policy`), `zapperBinding:` (field `binding`) and the `workerSidebarMode`
   row (field `mode`) with ordinary field-level LWW. A room that rejects a batch wedges the client's queue
   (see `RegistryDoc::enqueue_ops`), so this must ship before clients that
   write these rows reach users of that room.
2. Gate session push notifications with the same rules as `AttentionView::alerts`:
   resolve the session's chat to its target (thread root, captain via
   coordinator id/home device, cloud workspace), suppress while Settled or
   while Snoozed with `until > now`, resolve captains/workers through
   `zapperBinding:` rows when no catalog is available, suppress Zapper workers
   when the user's `workerSidebarMode` is `captainOnly`, suppress archived
   chats, honor `lastCompletedTurnAutomatic` for completions, and advance its
   own baselines while suppressed (using `lastCompletedTurnAt` so nothing
   from a quiet period is pushed after it ends).
3. Evaluate those rows as of each pushed batch (the client coalescer already
   keeps attention writes as ordering barriers).

Until then, desktop and browser behavior is complete, mobile push continues
as before, and no build claims otherwise. No backend change, rollout or
deployment was made, and no live push was validated.

## Validation notes

- Rust suites run through `python3 scripts/cargo_dev.py` (shared cache). On
  macOS run the engine suite with a canonical temp dir, for example
  `TMPDIR=/private/tmp/zt`: under the default `/var/folders/…` (a symlink to
  `/private/var/…`), 34 git/mirror/worktree/socket tests in unchanged modules
  fail with "Not a directory", path-prefix or `SUN_LEN` errors. With
  `TMPDIR` set, the full engine lib suite passes.
- Native UI (`zuse-ui --lib`, canonical `TMPDIR`, single-threaded): 2385
  passed, 2 failed. Neither failure has been run against the base commit, so
  whether they predate this change is unverified:
  - `settings::shortcuts::tests::conversation_controls_work_after_moving_out_of_shortcuts`
    fails deterministically, also in isolation (`shortcuts.rs:1360`, a menu
    option's debug bounds are missing). The patch does not change that page.
  - `shell::remote_workspaces::tests::computer_connections_reuse_one_window_and_retain_workspace_drafts`
    reported a leaked `AppState` handle once in the full run; it passed three
    times in isolation and in two `shell::` subset runs (514 passed). The new
    attention tasks and closures hold only weak Shell handles.
  - A parallel full run (through cargo) aborted with SIGABRT after 147
    tests without a message; its cause was not determined. Separately, running
    the test binary directly needs `RUST_MIN_STACK=16777216` (set for cargo in
    `.cargo/config.toml`); without it some shell tests overflow the stack.
- Notification cutoffs compare a session's host-clock completion time with
  the client's clock. Skew between devices only matters for events within
  that margin of a Reopen, expiry or reconnect: a completion just before the
  cutoff can cue, or one just after can stay silent.
- Browser: `bun test src`, `bun run typecheck`, `bun run lint`,
  `bun run build`. End to end: `node e2e/attention.mjs` with `ZUSE_SERVER`
  set to a freshly built `zuse-cli` and `ZUSE_CHROME` (disposable engine,
  profile and fixture agent; no providers).

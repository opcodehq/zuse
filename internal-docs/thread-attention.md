# Thread attention and sidebar layouts

Standard is the default device-local sidebar layout. It keeps the existing
project/device organization, Zapper panels, captain presentation and worker
rows. Activity is an optional unified layout selected in the sidebar View
options on browser and native. Switching layouts preserves pins, custom
sections, project organization and collapse settings, the open conversation,
drafts and Zapper data. There is no global worker visibility preference.
Activity View options exposes only Standard/Activity choices. Organization,
sort, density and custom-section controls apply to Standard and return when
switching back. Native keyboard traversal uses the same visible item count.

Both layouts retain the original Zappers section, captain and worker rows,
and its existing + creation button. Zapper creation and detail views are
unchanged; Activity only reorganizes regular threads.

Browser fixture captures: [Standard](images/thread-attention/standard.png) and
[Activity](images/thread-attention/activity.png).

## Activity layout

Activity lists regular thread roots exactly once. Sibling tabs aggregate into
their root. Captains and their workers remain in the original Zappers section
above the thread list and never appear in Activity shelves. Search covers all
threads, including quiet ones.

With several computers connected, native Activity shelves remain grouped by
computer. The layout chooser stays visible and switches the shared sidebar
immediately; each computer retains its own account state, attention and pins.
Activity overrides the saved Standard project grouping, which returns when
switching back. Keyboard slots follow the visible rows and route to the
computer that owns the conversation.

Entries partition in this priority order:

1. Explicit Snooze or Settle puts the thread in Snoozed or Settled, even if pinned.
2. Otherwise pinned threads stay Pinned.
3. Unpinned running work goes to Working; the rest goes to Active.

Pinned, Active and expanded Working use rich cards with title, status and
project/branch/location metadata. Snoozed and Settled use compact rows. Compact
Snooze labels show a concise local deadline; the accessible label retains the
full deadline. Working, Snoozed and Settled initially collapse and persist
locally. The selected thread remains visible even under a collapsed shelf.
The lower shelves rest near the bottom when there is room and scroll naturally
with longer lists. Counts include hidden shelf members. In Activity, the footer
counts running regular thread roots; it can differ from Working when running
work is pinned or explicitly parked. Zapper status stays in its original section.

Signals are classified once per snapshot using chat-root, session, ancestry
and worker-owner indexes. Browser rows and footer share a reactive batch;
native classification and footer counts each consume a batch map, never a
whole-catalog scan per root. Root walks are capped at 128 hops and parent walks
at 16, with cycle detection. Own-tab urgency, delegated owner permissions,
captain decisions/issues, fresh background work and offline filtering retain
their separate rules. Single-entry helpers wrap the batch for compatibility.

Native number shortcuts follow the same shelf order, collapse rules, selected
row exception and return sorting as the rendered list. Rename expands the
entry's Activity shelf rather than applying Standard's quiet filtering.

`crates/protocol/src/activity.rs` and its browser mirror
`apps/web-solid/src/core/activity-model.ts` define the shared classification
and tracker. Live turns, sibling tabs, child work, running subagents and
observable background tasks hold Working. Session freshness uses the shared
45-second window; both clients also gate running and held work by host presence. This does not
infer work from a pull request merely existing: a monitor must expose live
work through session state.

A question, approval, actionable plan or failure bypasses the exit grace,
including when a sibling is running. Activity card status and footer counts
use the same live signal for regular threads. Zapper moods, owner requests,
worker prompts and alert routing retain their existing presentation in both
layouts.

An ordinary stop starts a stable two-second exit deadline at its first
non-running observation. Continued work cancels it; repeated reads do not
extend it. On exit the thread returns to the top of Active. Return ordering
survives selection, read receipts and component remounts. Ephemeral trackers
reset on account/organization changes. These observations never write synced
attention policies.

Drops on Pinned pin and wake; Active unpins and wakes; Settled settles.
Working is automatic and Snoozed requires a deadline, so neither accepts a
manual state drop. Row menus provide explicit attention actions.

## Explicit policies and wake semantics

Attention is personal, independent of execution, archive and issue state.
Quiet work keeps running, including queues, supervision, terminals and
worktrees. Archive retains its existing lifecycle. Explicit unarchive reopens
attention only after a successful archived-to-active transition.

| Policy | Standard | Activity | Returns when |
|---|---|---|---|
| Active | ordinary presentation | Pinned, Active or Working | current execution and pin state |
| Snoozed | hidden from ordinary lists, silent | Snoozed | deadline, new urgency, Reopen or accepted human send |
| Settled | hidden from ordinary lists, silent | Settled | Reopen or accepted human send |

Snooze is always explicit. Starting a run never creates one. A routine
completion does not wake it. Newly urgent session events after the snooze's
canonical `since` timestamp wake it without a write; a question already pending
when Snooze was chosen can remain deferred. Expiry reclassifies according to
current execution without writing or replaying historical notifications.
Settle does not implement automatic settlement, schedules, worktree cleanup
or additional lifecycle behavior. Automated/scheduled messages do not reopen
quiet targets merely by being accepted.

The atomic wire policies are:

```json
{"mode":"active","changeId":"…"}
{"mode":"settled","changeId":"…"}
{"mode":"snoozed","changeId":"…","until":"2026-12-01T14:00:00Z","since":"2026-11-30T14:00:00Z"}
```

A missing policy means Active. Unknown policy fields are rejected. Older
Snoozed policies lacking `since` remain readable and wake at expiry rather
than guessing an urgency baseline. Native and browser record `since` when the choice is made; the engine
persists it as part of the atomic policy. SDK callers must supply it to opt
into early wake. `Session.lastUrgentAt` records each new question/approval/plan or
entry into failure and survives subsequent writes, heartbeats, completion and
persistence. Therefore a woken snooze does not re-hide when status changes or
the session becomes stale. Clients need a delivered session carrying that
stamp; older engines without the stamp cannot provide early wake. No synthetic
urgency is inferred from an old decision or issue without session metadata.

A new runtime session restores its durable urgent timestamp from the owning
host's session row in the current workspace before publishing an ordinary run.
Initialization reads happen outside the runtime status lock, only for absent
runtime rows; heartbeats perform no persisted reads. First-ever failure or
awaiting-input rows stamp urgency too. Completion-marker initialization remains
unchanged, and observation never writes attention policies.

## Targets, storage and control

`AttentionView` in `crates/protocol/src/attention.rs` is shared by native,
engine and viewport, mirrored in the browser attention model. Live sessions
must be attached with `with_sessions` when resolving early wake and alerts.

Targets are a thread root (`threadId`), a captain (`homeDeviceId`, `zapperId`),
or a cloud workspace (`workspaceId`). Tabs follow `thread_id`; side chats
inherit parent quiet state through a separate bounded, cycle-safe walk. Quiet
captains silence their linked member threads. Trusted `ZapperBinding` rows
preserve captain/worker resolution without a loaded catalog; coordinator
fallbacks are restricted to the appropriate home device. Bindings remain for
explicit attention policies and are not a worker suppression mode.

Policies live in per-user registry `preferences/attention:<canonical target
JSON>`, field `policy`, merged atomically by field-level HLC LWW. Trusted links
live in `preferences/zapperBinding:<chatId>`, field `binding`; authoritative
engines publish them. Deleting a chat, space's chats or captain cleans up the
corresponding policies/bindings. Pins and custom section placement are retained
while a thread is quiet.

`WatchSidebarPreferences` carries attention and bindings alongside pins and
sections. `Mutate` accepts `changeAttention` with `target`, `policy` and required
`expectedChangeId` (null for no observed policy). Identical retries succeed
without overwriting newer intent. Conflicting versions or reused change ids
return `attention.conflict`. Snooze deadlines must be future times. Engine
validation checks target identity and account/organization scope, including
rechecking scope after cloud catalog awaits. Agents' control grants and MCP
tools do not expose attention mutation.

An accepted human `QueueCommand` run/steer/chat command, `QueueMessage`, or
captain message operation reopens the resolved target. Invalid, rejected or
automated messages do not. Changes preserve execution and archive state.

Native and browser apply optimistic attention through `ChangeQueue`. Each
target has one write in flight and one latest queued intent. Unknown outcomes
stay pending until an authoritative snapshot confirms or a conditional retry
decides them. Undo is conditional on the exact version it wrote. Account and
organization transitions clear the overlay, dialogs, Undo and transition
history; stale replies cannot cross scope. Same-scope reconnects reconcile
pending choices. Writes wait for this scope's initial preference snapshot.
Timers only redraw at the nearest expiry or Working exit deadline, with long
Snoozes bounded to 24-hour timer intervals and re-armed from the stored time.

The SDK exports generated attention types, targets and bindings, the capability
`thread-attention.v1`, and `client.attention.watch` / `change`. Regenerate via
`cargo run -p zuse-protocol --example control_types` and verify with `-- --check`.

## Alerts and limits

Native session sounds/banners, PR alerts, browser notifications and viewport
completion cues use the shared attention gate with current sessions. Missing
or archived chats, side chats and quiet targets remain suppressed. Notification
baselines advance while suppressed. Policy/membership changes reseed silently;
a pure expiry uses its deadline as the cutoff. Early wake uses just before the
new urgent timestamp so that event itself can cue without replaying earlier
completions. `lastCompletedTurnAt` advances atomically with the durable
completion marker; heartbeats cannot turn an old completion into a new event.
Automatic captain completions retain their engine-recorded provenance and do
not chime. Clock skew between hosts and clients affects events close to a
cutoff. Reconnect/first observation may seed silently.

Mobile currently does not consume these attention policies and bindings for
its list, and has no Activity layout. The browser has no cloud workspace
sidebar rows; cloud attention is native plus SDK. No live desktop, mobile push,
backend deployment or real-provider behavior is established by the disposable
browser fixtures.

The backend registry room/push implementation is outside this checkout.
Before phone silence can be promised it must accept attention/binding rows,
resolve targets and urgency metadata using the same rules, honor automatic
completion provenance and event cutoffs, and evaluate attention in batch order.
The client coalescer preserves attention writes as ordering barriers. No
backend rollout or push verification is part of this change.

## Validation evidence

Prior integration validation recorded in `.context/activity-core-tests.log`:
protocol lib 319 passed, document lib 134 passed, engine lib 1055 passed and
4 ignored. The continuation stream additionally records 34 focused engine
session tests passing after urgency assertions. These are recorded earlier
runs, not a rerun of the full engine suite after this review.

Earlier native focused validation recorded 44 passing tests. A broader native
settings subset recorded 278 passed and one failure:
`settings::shortcuts::tests::conversation_controls_work_after_moving_out_of_shortcuts`
(missing menu debug bounds). An earlier broad UI run also reported an
intermittent remote-workspace AppState handle leak. Neither has baseline-main
proof and neither is claimed fixed here. Direct native test binaries require
`RUST_MIN_STACK=16777216`; Rust socket tests use `TMPDIR=/private/tmp/zt`.

Correction validation before rebasing is recorded in `.context/activity-fixes-*.log`:
321 protocol tests, 33 native Activity tests, 91 browser tests and the targeted
engine urgency-restart and completion-provenance regressions passed. Browser
typecheck passed; lint reported no errors and 28 warnings. Earlier focused SDK
validation passed 18 tests, and the live-session notification-cutoff regression
passed in the viewport crate.

The rebuilt CLI passed the disposable browser end-to-end flow recorded in
`.context/activity-correction-e2e.log`: automatic Working/return transitions,
manual Snooze/Settle and recovery, expiry, urgent wake without a preference
write, drag intent, persisted layout/collapse state and restoration of Standard
settings. Actual browser captures in `.context/activity-preview-final` show
the restored Standard view, Activity shelves and layout chooser. Native
live-desktop proof remains separate from compilation and test results.

After rebasing onto main, focused validation passed 331 protocol tests,
134 document tests, 35 engine session tests, 8 engine attention tests,
104 browser tests, 18 SDK tests, SDK generation checks, browser typecheck and
the disposable browser end-to-end flow. Lint reported no errors and 28 warnings.
The final multi-computer fix passes `cargo check -p zuse-ui --lib --tests`,
full Rust formatting and whitespace checks. Its native regression assertions
have not executed locally: the native build ran out of disk space and left an
unusable test executable. Hosted native checks are needed for that proof.

Final scaling correction: the plain Bun no-session snapshot benchmark in
`.context/activity-signals-benchmark.ts` measured the following single ascending
500/1,000/2,000-root pass (milliseconds; cold/JIT effects included):

| Roots | Previous per-root scan | Indexed batch |
| --- | ---: | ---: |
| 500 | 12 | 1.183 |
| 1,000 | 33 | 0.497 |
| 2,000 | 173 | 0.805 |

The previous measurements are the review baseline; the new run is recorded in
`.context/activity-fixes-benchmark.log`. These are pure signal timings, before
reactive/rendering overhead, and are not asserted as timing tests.

The Zapper presentation scope correction passed 105 browser tests, typecheck,
lint (0 errors, 28 warnings), native library/test type checking, formatting and
the disposable browser end-to-end flow. The flow verifies the original Zappers
section, worker rows and sole + creation entry in both layouts, and confirms
that Activity shelves exclude captains and workers. The Zapper creation form
and presentation component files match main.

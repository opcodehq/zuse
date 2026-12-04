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
A coordinator conversation whose Zapper is gone (no live captain or binding)
joins the regular roots once Standard releases it into its project.

Signals are classified once per snapshot using chat-root, session, ancestry
and parent indexes. Browser rows and footer share a reactive batch;
native classification and footer counts each consume a batch map, never a
whole-catalog scan per root. Root walks are capped at 128 hops and parent walks
at 16, with cycle detection. Own-tab urgency, fresh background work and offline
filtering retain their separate rules. Single-entry helpers wrap the batch for
compatibility.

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
survives selection, read receipts, component remounts and the project filter:
threads the filter hides are still tracked. Ephemeral trackers
reset on account/organization changes. These observations never write synced
attention policies.

Drops on Pinned pin and wake (reordering an existing pin never wakes it);
Active unpins and wakes; Settled settles. A drag that began under another
account or organization changes nothing.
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
| Snoozed | hidden from ordinary lists, silent | Snoozed | deadline, a newer urgent event, Reopen or accepted human send |
| Settled | hidden from ordinary lists, silent | Settled | Reopen or accepted human send |

A new cloud chat still starting for a snoozed or settled workspace stays out of
the sidebar with it. A failed launch stays listed as a failed launch (error
status, not the workspace's row) so its Retry and Delete remain reachable.
In Standard, renaming a quiet thread is refused with its attention state.

Snooze is always explicit. Starting a run never creates one. A routine
completion does not wake it. A snooze records its choice time as `since`; a
member session whose `lastUrgentAt` (a new question, approval or failure) is
newer than `since` wakes it before the deadline, derived from the session row
with nothing written. A question already pending when Snooze was chosen (its
marker at or before `since`) stays deferred. Expiry reclassifies according to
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

A missing policy means Active. Unknown policy fields are rejected. `since` is
the choosing client's clock; a snooze stored without it (an older client) ends
only at its deadline. Early wake compares each member session's `lastUrgentAt`
against `since` directly — one shared timestamp, no per-host watermark map, so
clock skew between the chooser and a session host can shift an event that lands
right at the boundary. Queued sends, retries and lost-reply resends carry the
policy unchanged.

`Session.lastUrgentAt` records each new question/approval/plan or entry into
failure and survives subsequent writes, heartbeats, completion and persistence.
A woken snooze therefore does not re-hide when status changes or the session
becomes stale. Clients need a delivered session carrying that stamp; older
engines without it cannot provide early wake. No synthetic urgency is inferred
from an old decision or issue without session metadata. A new runtime session
restores its durable urgent timestamp from the owning host's session row before
publishing an ordinary run; heartbeats perform no persisted reads, and
observation never writes attention policies.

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
JSON>`, field `policy` — one atomic value per target. Trusted links live in
`preferences/zapperBinding:<chatId>`, field `binding`; authoritative engines
publish them. Deleting a chat, space's chats or captain cleans up the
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

Native and browser apply attention optimistically through a per-target overlay:
the chosen policy shows at once and is sent as a conditional change against the
stored version. The engine's reply confirms it (adopt the snapshot), rejects or
conflicts (revert to the stored state), or is unknown after a transport drop
(keep showing until a later snapshot reconciles). Each authoritative snapshot
drops an overlay entry once the stored policy no longer matches the base the
write was made against — so a confirmed write, a rejection learned from a
snapshot, and a change from another device all clear it. There is no Undo; a
correction is just another choice. Account and organization transitions clear
the overlay and dialogs; stale replies cannot cross scope. Writes wait for this
scope's initial preference snapshot. Timers only redraw at the nearest expiry,
with long Snoozes bounded to 24-hour timer intervals and re-armed from the
stored time.

The SDK exports generated attention types, targets and bindings, the capability
`thread-attention.v1`, and `client.attention.watch` / `change`. Regenerate via
`cargo run -p zuse-protocol --example control_types` and verify with `-- --check`.

## Alerts and limits

Native session sounds/banners, PR alerts, browser notifications and viewport
completion cues use the shared attention gate with current sessions. Missing
or archived chats, side chats and quiet targets remain suppressed. Notification
baselines advance while suppressed, so nothing replays when attention returns.

The gate carries one viewer-clock cutoff, `since`: the moment a conversation
last stopped being quiet (a snooze expiring, or the urgent event that woke it,
taken just before that event). When a conversation reopens with its policies
otherwise unchanged, the baseline seeds at that cutoff so a completion that
happened while quiet does not cue, while the waking event itself still does.
Any other change of the gate (Reopen, Settle, attention first arriving, a
membership change) seeds silently. `lastCompletedTurnAt` advances atomically
with the durable completion marker; heartbeats cannot turn an old completion
into a new event. Automatic captain completions retain their engine-recorded
provenance and do not chime. Clock skew between hosts and clients affects
events close to the cutoff. Reconnect/first observation seeds silently.

Mobile currently does not consume these attention policies and bindings for
its list, and has no Activity layout. The browser has no cloud workspace
sidebar rows; cloud attention is native plus SDK. No live desktop, mobile push,
backend deployment or real-provider behavior is established by the disposable
browser fixtures.

The backend registry room/push implementation is outside this checkout.
Before phone silence can be promised it must accept attention/binding rows,
resolve targets and urgency using the same rules, and honor automatic
completion provenance and event cutoffs. No backend rollout or push
verification is part of this change.

## Validation

Run the browser tests, typecheck and lint from `apps/web-solid`, SDK tests
from `packages/sdk`, and verify generated control types with
`cargo run -p zuse-protocol --example control_types -- --check`.

Rust coverage lives in protocol attention/activity/notification tests,
document registry tests, engine session and attention RPC tests, native
attention/Activity/connected-computer tests, and viewport notification tests.
Run native tests with `RUST_MIN_STACK=16777216` and a single test thread;
use a canonical temporary directory for socket tests.

`apps/web-solid/e2e/attention.mjs` runs the disposable browser flow: explicit
Snooze/Settle and recovery, expiry and urgent wake, automatic Working/return,
drag intent, layout persistence, and the original Zappers section in both
layouts. Browser fixtures do not establish installed-desktop, live-provider,
mobile or server-side push behavior.

### Cue selection

Cue priority is Attention, then Request, then Done: a newly observed question
takes precedence over a completion in the same snapshot. Browser sound
selection chooses one strongest cue across a snapshot; native selects per
session, and viewport currently plays Done only.

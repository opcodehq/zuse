# Version skew

The desktop app, the cloud API server and the runtime on each cloud computer
ship on different schedules. Every mix this page lists as supported must work
with no error, no crash and no reconnect banner. A feature the other side
can't do yet is hidden or explained.

```text
desktop app  ── HTTP + account events ──▶  cloud API server  ── mailbox, gateway, grants ──▶  runtime
(user updates, weeks)                       (we deploy, minutes)                               (updates in place, hours;
                                                                                                asleep = stays old)
```

## Supported mixes

| Pair | Supported | How it happens |
| --- | --- | --- |
| desktop N-2 .. N, server N | always | users update when they like |
| desktop N+1, server N | while a deploy rolls back | the release ships after its server; a rollback undoes the server only |
| runtime N-1 .. N, server N | always | a sleeping computer keeps its runtime until it wakes and updates (#871) |
| runtime older than N-1, server N | best effort: must still read its update offer | a computer asleep for weeks; it updates first, then works |
| runtime N+1, server N | while a server rolls back | runtime releases are promoted after their server is deployed |
| base image runtime, server N | always | a computer that hasn't started runs its base's runtime; admission judges that runtime (`RuntimeCapabilities::of`) |

"N" counts releases of each side, not shared version numbers. Nothing compares
version numbers across processes.

Order of rollout: server first, then the runtime channel
(`register-runtime-release`), then the desktop release. A rollback goes the
other way, so the newer-than-server cases above exist only during a rollback.

## Rules for anything that crosses a process boundary

1. **Additive only.** A new field is optional (`#[serde(default)]`, or
   `Option` skipped when absent). Never rename or remove a field, never change
   its type, never give an old field a new meaning. Remove a field only after
   every supported peer stops reading it.
2. **Unknown fields are ignored.** No `deny_unknown_fields` on a type the
   other process writes. It stays only on (a) bodies the server reads from the
   app (apps are never newer than their server outside a rollback),
   (b) signed payloads re-serialized for verification (`SignedRelease`,
   `SignedHarnessBundle`: a field is a new signed format, offered only to
   runtimes that advertise it), and (c) operator input
   (`AgreementAssignment::from_operator_json`), and (d) authority metadata
   where an ignored field could widen access (the command actor a runtime
   reads, `crates/cloud-runtime/src/mailbox.rs` `CommandActor`): a new actor
   field is sent only to runtimes that advertise reading it.
3. **Unknown enum values have a fallback.** Either a variant marked
   `#[serde(other)]` that means "do the safe thing" (`Urgency::Background`,
   `AcknowledgmentState::OutcomeUnknown`, `HarnessOutcome::Failed`,
   `CloudRuntimeMode::ApprovalRequired`, the gateway's `Control::Unknown`), or
   the position is tolerant: a list drops the item
   (`zuse_protocol::skew::known_items`), an optional reads as absent
   (`skew::known_or_none`), a tagged record reads as a neutral one
   (`MessagePart` → empty text, `ToolCall` → `Unknown`).
4. **One bad item never fails the whole message.** Lists of records from a
   peer (catalogs, plans, Interns, pull request events, account events) drop
   what they can't read and keep the rest.
5. **New behaviour is a capability, never a version compare.** The runtime
   advertises capability strings at bootstrap and after each update
   (`zuse-cloud-runtime bootstrap-capabilities`, `identity::bootstrap_capabilities`).
   The server asks `RuntimeCapabilities` (`crates/cloud/src/runtime/capabilities.rs`),
   the only place it decides what a runtime can do:
   - `RuntimeCapabilities::recorded(row)`: what the started runtime advertised;
     for calls a running runtime makes (grants, update polls, mailbox leases).
   - `RuntimeCapabilities::of(conn, row)`: for admission of a call or message;
     a computer that hasn't started is judged by its base's runtime.
   An app tells the server what it understands by what it asks for: the
   account event ticket lists the newer event kinds it reads (`hintKinds`),
   and the server sends those kinds only to tickets that asked; the chat list
   request carries `chats=true` from apps that tell an Intern's rows from
   chats, and only those apps are sent Intern thread computers.
6. **Never bump a shared version to add something.** `cloud_task_commands::VERSION`,
   `rustSessionCommandVersion`, `CommandEnvelope::eligible`'s protocol, schema
   and key versions, the projection `schema_version` and grant
   `protocolVersion` are compared with `==` by released peers. Bumping one
   strands every computer or app that predates it. Add a capability and an
   optional field instead.
7. **A runtime always reads its update.** `ComputerUpdates` must decode on
   every runtime ever shipped: the harness half and the urgency can't fail the
   runtime offer, and `CommandAdmissionReceipt` (read by an old runtime from
   the new binary it stages) ignores fields it doesn't know.
8. **The server sends a runtime only what it can read.** A runtime that
   advertises `zuse-additive-wire-v1` (`skew::ADDITIVE_WIRE_CAPABILITY`)
   ignores unknown fields and values in commands, bindings, catalogs, grants
   and directives. One that doesn't predates these rules: send it only fields
   and values it already knew, or gate the new ones on a capability.
   A field that narrows authority (a scope, a restriction, an expiry) is
   always behind a capability, even to tolerant runtimes: an older reader
   ignores it and would grant more than meant. Control
   lane kinds and mailbox kinds are fixed lists on released runtimes
   (`crates/cloud/src/runtime/mailbox.rs` control filter,
   `crates/cloud-runtime/src/mailbox.rs` `runtime_mailbox_control_lane_invalid`);
   a new kind needs a capability and is leased only to runtimes with it.

## When the other side is older

| Older side | What the user sees |
| --- | --- |
| runtime lacks a capability a message needs | the server asks it to update in place (`RUNTIME_UPDATING`, the message waits); if no release has it, `RUNTIME_UPDATE_UNAVAILABLE` and the app offers "Update computer". Nothing reaches the old runtime. |
| runtime lacks an optional capability (live catalog, additive fields) | the feature is left out: the command is sent without it. No message to the user. |
| app doesn't know a plan, model, agent or reasoning level | not offered in that app; the rest shows. |
| app doesn't know an account event kind or frame | ignored; the sidebar refreshes on the next event it does know. |
| app doesn't know a tool or message part kind | the tool chip shows under its own name; an unknown part renders as nothing. |
| app predates cloud Intern computers (sends no `chats=true`) | neither Intern computers nor Intern thread computers are in its chat list. Its Interns view doesn't show cloud Interns; newer apps and Slack do. |

## When the user is asked to update

- **Computer:** never asked. Runtimes update themselves in the background
  (#871). A message that needs a newer runtime waits for that update; the app
  shows "Updating computer" and then sends it. Only a computer that can't
  update in place shows "Update computer" (recreate).
- **App:** never forced by an error. The server never refuses an older app; it
  sends the older shape (or nothing) to an app that didn't ask for the new
  one. The regular updater offers new releases. There is no minimum desktop
  version and none should be needed while these rules hold; if one ever is,
  the server must explain it in the app's own words, not fail requests.

## Tests

- `crates/protocol/tests/version_skew.rs` decodes messages as a newer peer
  writes them (`crates/protocol/fixtures/skew/*.json` plus inline cases) with
  this build's types: server → runtime commands and update offers, runtime →
  server reports, server → app billing, catalogs and records, and every enum
  fallback. Fix a failing case in the type, not in the test.
- `RuntimeCapabilities` unit tests: an older runtime lacks newer capabilities
  without an error.
- `chat_lists_leave_intern_computers_out` (PostgreSQL): no chat list holds an
  Intern computer; a thread computer is listed only to an app that asks for
  chats only.
- Engine `account_invalidations_are_bounded_and_never_accept_command_frames`:
  an unknown event kind is dropped from its batch, never run and never fails
  the batch.

## Audit (2026-12-16)

Every message type between the app and the server and between the server and
the runtime, checked for unknown fields, unknown enum values, missing fields
and new endpoints. Ranked by how likely it is to hit users. Line numbers are
at the branch that added this page.

### Fixed here

| # | Break point | Who breaks | Fix |
| --- | --- | --- | --- |
| 1 | Cloud chat history: `MessagePart` and `ToolCall` are tagged enums with no fallback (`crates/model/src/parts.rs:223`, `crates/protocol/src/agent.rs:826`), read from the projection a newer runtime writes (`crates/cloud-projection/src/reader.rs:318`) and the live stream | app older than runtime: "Saved cloud history is unavailable" for the whole chat | unknown part → empty text, unknown tool → `ToolCall::Unknown` |
| 2 | Intern computers and Intern thread computers listed as chats to apps from before them (`crates/cloud/src/store.rs`, `Store::workspaces`; only apps sending `chats=true` were spared the computers, and no app the thread computers) | apps up to 0.28.0-preview.8 and the phone apps; archiving an Intern computer failed with `intern_computer_not_archivable` (`crates/cloud/src/runtime/lifecycle.rs`) | the server never lists an Intern computer, and lists a thread computer only to apps that send `chats=true` |
| 3 | Run commands: `CloudSessionCommand`, `RuntimeBinding`, `RuntimeSession`, `CatalogUpdate` were `deny_unknown_fields` and the catalog's `ReasoningLevel`/`HarnessId` had no fallback (`crates/protocol/src/cloud_commands.rs:30`, `cloud_task_commands.rs:343`, `cloud_catalog.rs:119`, `agent.rs:461`); decoded at `crates/cloud-runtime/src/mailbox.rs:581` | runtime older than server: every message fails `command-payload-invalid` once the server adds a field or a reasoning level | fields ignored; unknown levels, models and agents dropped from the catalog |
| 4 | Self-update: one combined poll (`crates/cloud-runtime/src/updates/checks.rs:110`) failed on any harness directive or urgency the runtime couldn't read; `CommandAdmissionReceipt` (`crates/cloud-runtime/src/capabilities.rs:14`) rejected a newer binary's receipt | old runtime can never update in place | harness directives read item by item, `Urgency` falls back to background, receipt ignores new fields |
| 5 | Billing: `PlanId` gained `cloud-max-2x`/`-4x` with no fallback (`crates/protocol/src/cloud_billing.rs:369`), decoded at `crates/ui/src/settings/cloud_billing.rs:576` | older apps: whole billing page "invalid response" for those subscribers; catalog fell back to built-in prices | unknown plan in a summary reads as absent, unknown offers dropped, unknown hold reason reads as none |
| 6 | Account events: a batch with an unknown kind was rejected and never acknowledged (`crates/engine/src/cloud/events.rs:517`); an unknown frame type reconnected | app older than server: reconnect loop, sidebar stops updating | unknown events dropped, unknown frames ignored |
| 7 | Gateway `Control` frame tagged enum with no fallback (`crates/rpc/src/cloud.rs:580`) | runtime older than gateway: drops the connection on a new control type | `Control::Unknown`, ignored |
| 8 | Ad hoc capability reads: `runtime_capable` judged only the bootstrap receipt, also at admission (the live catalog sealed into a message, handoff to a device, the runtime update status), so a computer that hadn't started was "old": the bug class behind the Intern first message `RUNTIME_UPDATE_UNAVAILABLE` (#1011). | new computers: catalog missing from the first message, "needs an update" for handoff and update status | one `RuntimeCapabilities`: `recorded` for calls from a running runtime, `of` (base runtime before the first start) for admission; `runtime_capable` deleted |
| 9 | Strict records a newer peer writes: `SealedProviderGrant`, workload `Plain`, `MessageSend`/`ComposerInput`, `CheckoutPlan`, `EnvironmentRecipe` and nested, `MachineSkill`/`MachineFile`, `AccessScope`, intern relay `Call`/`Reply`/`Page`, `AutomationDispatch`, parked `Wake`; runtime → server `Progress`, `BackgroundWork`, `ProviderGrantRequest`, `RuntimePreparationUpdate`; server → app `ComputerSize`, `WorkspaceAgreement`, `AgreementCapabilities`, `MemberLimit` | the older reader: sign-in, secrets, previews, Intern calls, team commands, provider picker or billing fail on one added field | `deny_unknown_fields` removed; operator agreement files stay strict |
| 10 | Bootstrap `launchIntent.runtimeMode` (`CloudRuntimeMode`, `crates/protocol/src/cloud.rs:63`), decoded at `crates/cloud-runtime/src/authority.rs:482` | runtime older than server: computer never enrolls on a new mode | unknown mode reads as approval required |
| 11 | Intern snapshots decoded as one list (`crates/ui/src/state.rs:2757`) | one unreadable Intern hid all of them | read item by item |
| 12 | Pull request links: owned, inbox and mentions decoded as whole lists (`crates/engine/src/pull_request_links.rs:483`) | one new event kind stopped all pull request activity on that app | read item by item; unread events stay for an app that can read them |
| 13 | `AcknowledgmentState`, `HarnessOutcome` from a newer runtime | server rollback: mailbox loop and harness attestations fail | fall back to outcome unknown and failed |

The `exec_command` unknown-field errors were not version skew: models sent
arguments the native tool schema doesn't have (`exec_command.max`), and the
schema rejects unknown arguments on purpose
(`crates/harness/src/native_tools/schema.rs:92`). #1017 made the rejection
list the accepted parameters so the model corrects itself.

### Listed, not fixed here

| # | Break point | Who breaks | What to do |
| --- | --- | --- | --- |
| L1 | Released runtimes and apps keep their strict decoders: everything fixed above helps only builds from this release on | runtimes and apps already in the field | rule 8: send them only what they read; no field additions to run commands, grants or bootstrap for runtimes without `zuse-additive-wire-v1` |
| L2 | Lifecycle `Directive.action` (`crates/protocol/src/cloud_lifecycle.rs:14`, read at `crates/cloud-runtime/src/authority.rs:363`) and `RuntimeRequest` (`:59`) have no fallback | runtime older than server: sleep and park handshake fails on a new action | add an action only behind a capability |
| L3 | `SessionCommandPayload` (tag `kind`) and the mailbox control lane kinds (`crates/cloud-runtime/src/mailbox.rs:852`, server filter `crates/cloud/src/runtime/mailbox.rs:401`) | runtime older than server: a new kind is rejected, or kills the mailbox loop in the control lane | new kinds only behind a capability |
| L4 | `ExecutionState` (`crates/protocol/src/cloud_task_commands.rs:305`), `ProgressPhase`, `GrantReason`, `PreparationStage`, `CloudStoragePhase` read by the server from the runtime | server rollback with a newer runtime: progress reports fail | add values only after the server that reads them is deployed |
| L5 | App-side enums without fallback: `BillingStatus` (`cloud_billing.rs:5`), `InternStatus` (`interns.rs:515`), `Visibility` (`publications.rs:29`), handoff `State` (`cloud_handoff.rs:79`), `MessageSource` (`slack.rs:8`), `SubagentStatus`, `DoneStatus`, `ReasoningLevel`/`SandboxLevel` in a saved `ChatConfig` | app older than server or runtime | add a fallback when each next changes; snapshots and lists already drop what they can't read |
| L6 | Equality version checks: task commands `VERSION == 2` (`crates/protocol/src/cloud_task_commands.rs:8`), envelope `eligible` (`cloud_commands.rs:138`), grant `protocolVersion == 1`, projection `schema_version == 1` (`crates/cloud-projection/src/reader.rs:318`), `CommandAdmissionReceipt::valid` (`crates/cloud-runtime/src/capabilities.rs:44`), provider picker `command_admission_version == Some(2)` (`crates/ui/src/pickers/cloud/providers.rs:45`) | everyone, the day one is bumped | rule 6: frozen; never bump |
| L7 | `SignedRelease`, `SignedHarnessBundle` stay strict (`crates/protocol/src/cloud_runtime_updates.rs:104`, `cloud_harness_updates.rs:52`) | a new signed field fails verification on older runtimes | by design: a new signed format is a new domain string behind a capability |
| L8 | Server request bodies stay strict (`CloudWorkspaceCreateRequest`, `crates/protocol/src/cloud.rs:366`, and the other `*Request` types) | newer app during a server rollback: 400 when it uses the new field | apps send a new field only when the server advertised it |
| L9 | Unknown 409/403 codes show "Cloud couldn't do this right now (code)" (`crates/engine/src/cloud.rs:132`, `:159`) | app older than server | new conflict codes need wording an older app can show; prefer existing codes |
| L10 | `version_triple` drops `-preview.N` (`crates/protocol/src/lib.rs:85`), used for device-to-device gates | local devices only, not server or runtime | out of scope here |
| L11 | Apps up to 0.28.0-preview.8 with Interns turned on found cloud Interns through the chat list | those apps no longer list cloud Interns | expected: they predate Intern computers; newer apps, phones and Slack show them |
| L12 | Command actor stays strict (`crates/cloud-runtime/src/mailbox.rs` `CommandActor`) | runtime older than server: team commands fail `command-author-access-unavailable` if the server adds an actor field | by design (an ignored field could widen access): new actor fields only behind a capability |

# Version skew between desktop, server and runtime

The app, the cloud server and each computer's runtime ship on different
schedules; whenever one side assumed the other was on its own release, users
got errors, missing features or locked chats.

The contract (rules, supported mixes, audit of every boundary) lives in
[`../version-skew.md`](../version-skew.md). This page is the incident record
and the list of guards. Read both before changing anything that crosses a
process boundary.

## Symptom (what the user saw)

- "This computer needs an update to take files or a different access mode.
  Use Update computer." on a brand-new computer or a new cloud Intern's first
  message (`RUNTIME_UPDATE_UNAVAILABLE`).
- A first message on a new computer failed with "model unavailable" or
  `managed_inference_http_503`, then worked a few seconds later.
- A new cloud Intern never appeared; its Interns list stayed empty.
- Regular Codex/Grok cloud chats refused to send on the released app: "This
  agent needs one usable connection."
- Older apps listed Intern computers as plain chats; archiving one failed.
- A whole cloud chat's history showed "Saved cloud history is unavailable"
  after a newer runtime wrote a part kind the app did not know.
- Billing page "invalid response" for Cloud Max 2x/4x subscribers on older
  apps.
- A reconnect loop and a sidebar that stopped updating when the server sent an
  account event kind the app did not know.
- A message to an older computer locked the chat with an unknown outcome.

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
| --- | --- | --- | --- |
| 2026-11-12 | #120 (staging incident) | A new app sent files uploaded straight to the computer and per-message access modes (#114, #112) to computers on older runtimes. The runtime failed the command, it became `outcome-unknown` and the chat locked. | Runtime advertises `rust-direct-uploads-v1` / `rust-message-access-mode-v1`; admission refuses with `cloud_computer_runtime_outdated` before enqueueing. Start of capability gating. |
| 2026-11-12/13 | #133, #145 | Storage enrollment refused unknown capability names, so a newer runtime would fail against a rolled-back server. | #133 accepts unknown (well-formed) names; #145 fixed the test that still expected a refusal. |
| 2026-12-15 | #937 → #946 | #937 changed how credit and native subscription turns run without adding a capability. New computers run their first turn on the runtime baked into the base (old), which advertised the v1 strings, so admission sent those turns to code that failed them ("model unavailable", `managed_inference_http_503`). | #946: `Billing::turn_capability()` names `rust-managed-inference-v2` / `rust-native-models-v2`; a runtime lacking it gets a demand update and the turn waits. Base `zuse-base-7909f417` rebuilt by hand. See `internal-docs/base-follows-runtime.md`. |
| 2026-12-15 | #955 | The bootstrap carried `internLaunch` / `launchChoice` only to runtimes advertising the matching capability. A base runtime without it updated in place, kept its cached bootstrap (boot token spent), and never created its Intern (prod E2E: `/interns` empty for 15 min). | Send the sealed launch fields to every runtime; old runtimes ignore the keys, the updated one reads them. |
| 2026-12-15 | #939 | Native models (2026-12-14, runtime 9f8beba2) were listed under the Zuse harness in the legacy `providerAgentCatalogs` that released apps read; those apps looked for a "zuse" connection and refused to send. | One `Billing::of(harness, model)` rule; the legacy catalogs keep each subscription model under its own agent. |
| 2026-12-15 | #943 | Intern computers and Intern thread computers were only left out of chat lists for apps sending `chats=true`; apps up to 0.28.0-preview.8 and the phone apps listed them as chats. | Fixed in #1033 (below). |
| 2026-12-16 | #1011 | Admission read capabilities only from the bootstrap receipt; "no receipt" meant "advertised nothing". Every new cloud Intern's first call (`cloudInitialize`, made about 6 s before bootstrap) got `cloud_computer_runtime_update_unavailable`. Staging had zero `zuse.intern.call` rows ever. | `RuntimeCapabilities`: a computer that has not started is judged by the `bootstrap_capabilities` of its base's runtime release. |
| 2026-12-16 | #1033 | Audit of every boundary after a day of skew bugs (owner rule `no-visible-reconnects-version-skew`). Strict `deny_unknown_fields` run commands (every message would fail `command-payload-invalid` once the server added a field), an update poll an old runtime could not read, tagged `MessagePart`/`ToolCall` with no fallback, `PlanId` with no fallback, account events and gateway control frames that dropped connections, 11 ad hoc `runtime_capable` reads. | Contract `internal-docs/version-skew.md`; tolerant readers, `#[serde(other)]` fallbacks, `skew::known_items`; one `RuntimeCapabilities` (`recorded` / `of`); new runtimes advertise `zuse-additive-wire-v1`; chat lists never hold Intern computers. Not tried on staging before merge (PR body). Shipped in 0.28.0-preview.11 (#1034). |
| 2026-12-16 | #988 (adjacent) | Native Grok requests failed `http_426`: the upstream endpoint refuses requests without a client version header. Not our skew, same shape: one side assumed the other's version. | Send the installed Grok CLI version, with a pinned fallback. |
| 2026-12-19 | #1127, fixed by #1134 | Desktops started sending `zusePromptSuggestions: true` in every run's model options. The cloud server refuses any model option its catalog doesn't offer, so cloud sends failed `cloud_task_model_option_invalid` (staging gate flow 7). It never reached prod because the gate ran before the release. | The server drops it with the other device-only options (`DEVICE_MODEL_OPTIONS`, alongside #1109's). A new per-run client flag must be added there, or be offered by the cloud catalog, in the same PR. |
| 2026-12-20 | #1146, fixed by swarajbachu/intern-rename-stored-names | The Zapper to Intern rename changed string literals that are stored data or wire contracts: SQL table and column names no migration creates (every Slack and Discord Intern query failed `cloud_database_unavailable`; caught by the cloud CI Discord test before any deploy), owner keys, command ids, the snapshot sealing label (existing sealed snapshots would no longer open), the Drive folder, synced registry row ids, saved automations, settings keys, the relay compression dictionary, chat-id prefixes, HTTP routes, JSON fields, error codes and RPC method names. Readers had been taught the old names, but writers sent only new ones, so old peers could not read new data. Not released anywhere. | Stored and wire names stay the pre-rename ones; Intern lives only in Rust identifiers and user-visible text. Writers emit `zapper*` names, readers accept both (`zuse_protocol::interns::legacy`). Guard tests: `db::sql_names_lint`, `crates/protocol/tests/intern_wire_names.rs`, the relay dictionary hash, the snapshot opened under its old label, and the v0.28.6 SQLite schema in `interns::migrate` tests. |
| 2026-12-24 | message model on the branch, before merge | The run binding got an `attempt`, only for log lines. Runtimes up to 0.27.x refuse a field they don't know there, so every message to such a computer failed `command-payload-invalid`. The old-runtime jobs of `cloud.yml` found it; the suites run by hand did not have such a runtime. | The field is gone; the server logs the attempt with the message's Reference itself (SKEW-12). |
| 2026-12-31 | #1477, caught by the app check on staging (flow 11) before any rollout; every earlier rollout that added a feature had it too | The app kept what a computer said about itself on the first connection and refused any later answer that differed in anything: its features, its Cursor SDK version, its name. A computer that updated during an open chat came back with one feature more (`lead-v1`), so the app gave the connection up. An Intern's chat was locked: "Couldn't send: The computer identity or runtime changed. Reopen it from Remote access…". An ordinary cloud chat kept answering through the server, but its live connection was gone until it was opened again (seen in the app: "remote connection identity changed; stopped"). Two tests held the app to that. Between 0.30.x and 0.31.0 the list changed as well, so chats open during that rollout could be hit too. | The app compares only the computer, the profile, the workspace and its binding, and takes over the rest (SKEW-18). Apps up to 0.31.0 cannot be changed: a cloud computer leaves out `lead-v1`, which it has no use for, so its list is the one 0.31.0 computers send. |

Not version skew, though it looked like it on 2026-12-16: `exec_command`
"unknown field" errors were models sending arguments the tool schema does not
have (#1017).

## Root causes

1. **Behaviour changed without a capability.** The server decides what a
   runtime can do only from capability strings. A runtime change that keeps the
   old string (#937) or a server change that assumes the new runtime (#955) is
   invisible to admission, and the old runtime runs code that fails.
2. **A new computer runs its base's runtime first.** The in-place update lands
   seconds after boot (#871), so the first turn, the first Intern call and the
   bootstrap all meet the base runtime, which can be days or weeks old because
   bases are rebuilt by hand. Every "works on my computer" test used an already
   updated computer.
3. **"No record" read as "old".** Capability checks read only the bootstrap
   receipt, so a computer in its first seconds was treated as the oldest
   possible runtime (#1011).
4. **Strict decoders on types another process writes.** `deny_unknown_fields`
   and tagged enums without a fallback turned every additive change into a
   hard failure for whichever side was older. One unreadable item failed a
   whole list (catalog, billing, account events, history).
5. **Older apps were never considered.** Server responses changed shape for
   all apps at once (legacy catalogs in #939, chat lists in #943) while released
   apps keep reading the old shape for weeks.
6. **Released peers keep their strict decoders.** #1033 fixes readers from
   preview.11 on; every runtime and app already in the field still rejects
   unknown fields in run commands, grants and bootstrap. The server never
   checks `zuse-additive-wire-v1` before adding a field (no code reads it).
7. **The old-runtime CI job gated nothing until 2026-12-24.** It was
   `continue-on-error`, skipped itself without credentials and listed only 0.27.8
   and 0.26.0. It now fails its run. It still runs only on `workflow_dispatch`,
   and its tests never send a command as today's server writes it: with
   `runtimeBinding` renamed on the wire, 0.29.3 passed all 19. The
   suite now has a test that does, and in the `old-runtime-flows` job 0.28.0
   and 0.29.3 act as the computer in four desktop flows
   (`scripts/old-runtime-flows.sh`).

## Fixes that worked / fixes that didn't

Worked:
- **Capability per behaviour, with a demand update** (#120, #946): a message
  the old runtime would fail waits for an in-place update instead of failing.
  Durable because the table that maps turn kinds to capabilities is pinned by
  tests on both sides.
- **Send data unconditionally when old readers ignore it** (#955): cheaper and
  safer than gating, because the runtime the computer updates to needs it.
- **One resolver** (#1011, #1033): `RuntimeCapabilities::of` for admission
  (base runtime before the first start), `recorded` for calls a running
  runtime makes. Replaced 11 ad hoc reads; the next caller cannot pick the wrong
  source.
- **Tolerant readers with a written contract and fixtures** (#1033): each
  newer-peer case failed on `origin/main` types before the change.

Did not work, or only partly:
- **Gating the sealed launch on the first runtime's capability** (before #955):
  correct for that runtime, wrong for the one it becomes.
- **Treating a missing receipt as an old runtime** (#120 to #1011): safe for
  sleeping computers, wrong for brand-new ones.
- **Per-symptom fixes on 2026-12-15/16** (#939, #946, #955, #1011 in two days):
  each closed one path; the audit in #1033 found 13 more. The owner's
  architecture-over-patches rule applies here.
- **Hand-rebuilt bases as the fix for runtime lag** (#946 follow-up): works for
  one release, then lags again. Part 2 of `base-follows-runtime.md` (base
  rebuilt with each runtime release) is still a proposal.

## Invariants

| ID | Invariant | Enforced by | Status |
| --- | --- | --- | --- |
| SKEW-01 | A record a newer peer writes with extra fields decodes with this build's types. | `crates/protocol/tests/version_skew.rs` `records_from_a_newer_peer_read_with_new_fields`, `a_runtime_reads_a_newer_servers_run_command` (fixture `crates/protocol/fixtures/skew/session-command.json`) | TESTED |
| SKEW-02 | An enum value a newer peer adds reads as its safe fallback. | `version_skew.rs` `enum_values_from_a_newer_peer_read_as_their_fallback`; `crates/model/src/parts.rs` `parts_from_a_newer_peer_read_instead_of_failing_the_history`; `crates/rpc/src/cloud.rs` `a_control_from_a_newer_gateway_is_ignored_not_fatal` | TESTED |
| SKEW-03 | One unreadable item never fails a list (catalog, plans, account events). | `crates/protocol/src/skew.rs` `a_newer_value_in_a_list_is_dropped_and_the_rest_are_kept`; `version_skew.rs` `an_app_reads_a_newer_servers_billing`, `an_app_reads_a_newer_servers_agent_catalog`; `crates/engine/src/cloud/events.rs` `account_invalidations_are_bounded_and_never_accept_command_frames` | TESTED |
| SKEW-04 | An old runtime always reads the update offer that makes it current. | `version_skew.rs` `a_runtime_reads_a_newer_servers_update_offer` (fixture `skew/computer-updates.json`); signed format pinned by `crates/protocol/src/cloud_runtime_updates.rs` `signing_bytes_match_the_release_pipeline_fixture` | TESTED |
| SKEW-05 | Reports an older runtime writes (update and CLI attestations, CLI poll, command acks, turn progress) still decode on today's server. | `crates/protocol/tests/version_skew.rs` `messages_an_older_runtime_writes_still_read` (exact 0.27.8 JSON) | ADDED |
| SKEW-06 | A computer that has not started is judged by its base's runtime; a started one by its receipt; a receipt without a list is an old runtime. | `crates/cloud/src/runtime/capabilities.rs` `a_started_runtime_is_judged_by_its_receipt_alone`, `an_older_runtime_lacks_newer_capabilities_without_failing`; PostgreSQL case 0 in `crates/cloud/src/runtime/admission_batch/tests/runtime_updates.rs`, run by `admission_batch::tests::v2_initial_write_is_atomic_under_the_actual_restricted_role` | TESTED |
| SKEW-07 | Every billed turn kind names the runtime capability that can run it, and the runtime advertises each one. | `crates/protocol/src/cloud_launch/tests.rs` `each_billed_turn_names_its_runtime_capability`; `crates/cloud-runtime/src/identity.rs` `every_billed_turn_capability_is_advertised` | TESTED (billed turns only; other behaviour changes rely on review) |
| SKEW-08 | Launch data the updated runtime needs reaches every runtime, whatever the first one advertises. | `crates/cloud/src/runtime.rs` `the_sealed_launch_reaches_every_runtime_so_an_update_keeps_it` | TESTED |
| SKEW-09 | Chat lists never hold an Intern computer; thread computers only for apps sending `chats=true`. | `crates/cloud/src/store/intern_computer_tests.rs` `chat_lists_leave_intern_computers_out` (PostgreSQL) | TESTED |
| SKEW-10 | Released apps reading the legacy `providerAgentCatalogs` find each subscription model under the agent whose connection pays (never under Zuse). | MISSING. PostgreSQL test next to `crates/cloud/src/managed_bases.rs` launch catalogs: seed native models available and a Codex + Grok connection, call the `LaunchCatalogs` builder, assert no `zuse` provider entry lists `chatgpt/*` or `supergrok/*` and the Codex entry does. Catches #939 coming back. | MISSING |
| SKEW-11 | Frozen `==` versions are never bumped (admission receipt 2, envelope protocol 3, schema/key 1). | `crates/cloud-runtime/src/capabilities.rs` `legacy_receipt_serialization_stays_exact_and_agent_support_is_explicit`; `crates/protocol/src/cloud_commands.rs` `cloud_command_original_v3_aad_and_wire_round_trip`. Grant `protocolVersion` and projection `schema_version` have no pin. | TESTED (partial) |
| SKEW-12 | A command for a computer that did not name the capability for a new field carries only what the strict types of 0.26 to 0.27 read. Nothing new goes into `RuntimeBinding`, `RuntimeSession` or `CloudSessionCommand` without one. | `crates/cloud/src/runtime/admission_batch/tests/old_computers.rs` `a_runtime_that_reads_commands_strictly_reads_every_command_it_is_sent` (every kind of command, read with a frozen copy of those types) | ADDED |
| SKEW-13 | New lifecycle actions, mailbox kinds and `SessionCommandPayload` kinds go only to runtimes advertising a capability for them (audit L2, L3). | MISSING. Unit test in `crates/cloud/src/runtime/mailbox.rs`: for a receipt with only the capabilities of the oldest supported runtime, the control-lane filter and lifecycle directive builder emit only the kinds in a frozen fixture list. | MISSING |
| SKEW-14 | The old-runtime suite runs against the runtimes computers actually boot, and blocks merges that break them. | PARTLY. A dispatched run fails when a listed runtime breaks or cannot be downloaded (`old-runtime`), or misreads a command as the current server writes it (`old-runtime` with `rust_cloud_guest_reads_commands_as_the_server_writes_them`, and `old-runtime-flows`). Missing: run `old-runtime` in `.github/workflows/cloud.yml` on PRs touching `crates/protocol`, `crates/cloud/src/runtime`, `crates/cloud-runtime`; flows on 0.26.0 and 0.27.8, which cannot join the loopback stack; add a check in `infra/cloud/tests/` that every stable base's runtime sha is in `infra/cloud/runtime-compat.json`. | MISSING |
| SKEW-15 | Unknown capability names from a newer runtime are accepted; malformed ones refused. | `crates/cloud/src/runtime_releases.rs` `capability_names_tolerate_unknown_names_but_not_bad_shapes` | TESTED |
| SKEW-16 | Every `zuse_rust_*` table named in cloud SQL is created by a migration, and no SQL names an `intern` table or column. | `crates/cloud/src/db/sql_names_lint.rs` `sql_names_only_tables_and_columns_the_migrations_create` | ADDED |
| SKEW-17 | A rename never changes a stored or wire name: renamed types write the pre-rename names and read both. | `crates/protocol/tests/intern_wire_names.rs`; `crates/remote/src/session.rs` dictionary hash test; `crates/cloud/src/runtime/intern_snapshots.rs` `a_snapshot_sealed_before_the_rename_still_opens`; `crates/engine/src/interns/migrate.rs` tests (exact v0.28.6 schema) | ADDED |
| SKEW-18 | A computer that comes back from an update with other features, versions or another name is the same computer: open chats go on, with the new features. Another computer, profile or workspace is refused. While apps up to 0.31.0 are in use, the feature list of cloud computers does not change. | `crates/ui/src/state/remote_connection/tests.rs` `native_paired_reconnect_uses_fresh_encryption_without_replaying_a_write`; `crates/engine/tests/local_first.rs` `a_cloud_computer_leaves_out_the_lead`; app check flow 11 on a computer that updates mid-chat | ADDED |

## Before you touch anything that crosses a process boundary, read this

1. Read [`../version-skew.md`](../version-skew.md) rules 1 to 8 and the
   "Listed, not fixed" table. If your change touches a listed break point, you
   are about to ship one of them.
2. New field: optional (`#[serde(default)]` or `Option`), never required,
   never renamed. If a runtime older than preview.11 reads it, it must not be
   sent to that runtime (rule 8, SKEW-12).
3. New enum value: does the reader have a `#[serde(other)]` fallback or sit in
   a tolerant list? If not (`Directive.action`, `SessionCommandPayload`,
   mailbox kinds, `ExecutionState`, app enums in audit L5), gate it on a
   capability.
4. New runtime behaviour, or old behaviour with a new meaning: add a new
   capability string in `crates/cloud-runtime/src/identity.rs`
   `bootstrap_capabilities` and check it through `RuntimeCapabilities`
   (`crates/cloud/src/runtime/capabilities.rs`). Never read
   `runtimeBootstrapReceipt` yourself. Never compare version numbers.
5. Do not bump `cloud_task_commands::VERSION`, `PROTOCOL_VERSION`,
   `schema_version`, `key_version`, grant `protocolVersion` or projection
   `schema_version`.
6. Changed a response the desktop reads? Check what the oldest supported app
   (N-2) does with it: legacy fields (`providerAgentCatalogs`), list
   membership (`chats=true`), unknown codes (audit L9).
7. Add a case to `crates/protocol/tests/version_skew.rs` for the message you
   changed, in both directions (newer peer writes it, older peer writes it).
   Run `cargo test -p zuse-protocol --test version_skew`.
8. Drive it on staging with mixed versions before merge
   (`test-on-staging-before-merge`):
   - a brand-new computer (base runtime, first message within seconds of
     create), including a new cloud Intern;
   - a computer that slept since the previous runtime release, woken by a
     message;
   - the released desktop build (not your branch) against the branch server;
   - for a runtime change, the previous runtime against the branch server
     (`old-runtime` job via workflow_dispatch, or a staging computer pinned to
     the old release).
9. After a runtime release, check that the base new computers boot carries a
   runtime that advertises what admission now requires
   (`internal-docs/base-follows-runtime.md`).

## Related

- [updates.md](updates.md): the in-place update that turns a skewed runtime
  into a current one; demand updates.
- [base-runtime-rollouts.md](base-runtime-rollouts.md): bases that lag the
  runtime, which is why new computers start skewed.
- [cloud-intern-parity.md](cloud-intern-parity.md): Intern first-call and
  sealed-launch failures (#955, #1011) from the Intern side.
- [reconnect.md](reconnect.md): unknown frames and event kinds that used to
  reconnect.
- [verification-gaps.md](verification-gaps.md): why updated computers hid
  base-runtime bugs in testing.

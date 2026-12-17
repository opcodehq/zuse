# Cloud Zapper is not the local Zapper (UI and behaviour drift)

A cloud Zapper was built as a cloud chat with Zapper parts patched on, so every surface that asked "is this a Zapper?" or "how does a Zapper behave?" had a second, cloud-only answer, and each fix repaired one of them while the rest stayed different.

## Symptom (what the user saw)

- "Create Zapper, Runs on: Cloud" made a plain cloud chat instead, failed with "bad params: Select a cloud computer", or asked to "Connect Claude" while Codex was connected.
- Opening a new cloud Zapper showed an empty "Cloud chat" tab, "You no longer have access to this chat.", or a red "Saved cloud history is not available yet." card.
- The cloud Zapper looked like a cloud chat: cloud tab strip with `+`, "Do anything…" composer, no Zapper header or panel.
- Picking an answer to the Zapper's question did nothing; the send arrow stayed inert and Stop stayed on.
- The Zapper said it had no code ("None linked yet") and asked permission for trivial commands.
- Worker threads appeared under Projects as "[Delegated by cloud…" chats with $0.00 cost and an empty transcript, and stayed after the Zapper was deleted.
- The Zapper never started a worker, misread a worker as finished after every answered question, and could not read its own worker's chat.
- After 0.28.0-preview.11: the Zapper started empty and its hello appeared only after the owner typed; the working line was the generic "Agent working…" instead of the Zapper animation; the background-agent panel was empty; usage read $0.00; a deleted Zapper still showed as a chat; "my local zapper keeps answering", the cloud one did not.

## Occurrences

All dates are UTC merge dates from `gh pr view`; owner reports come from the session log.

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-12-11 | #792 (`0fc54c25d`) | Cloud Zappers introduced: coordinator and workers on cloud computers, files on Drive. Desktop access left as a follow-up. | Origin of the class: the cloud side reused the cloud chat transport. |
| 2026-12-12 | #822 (`ce3e3a883`) | Files lost after interrupted migration, worker completion reports missed. | Durable journal, receipts, reports persisted through retries. |
| 2026-12-14 | #914 (`dd9e993fd`) | Desktop create/open. Coordinator and worker conversations "open through the normal cloud chat view". The create path also read the new computer id one level too high (found later in #1005). | Shipped the cloud-chat-shaped surface that later PRs patched. |
| 2026-12-15 | #943 (`5ac91e5e5`) | Owner: the launch "never created a Zapper", it made a cloud chat under the project. Second request failed with "bad params"; the computer listed as an untitled chat. | Launch carries the Zapper; Zapper computers never list as chats. |
| 2026-12-15 | #968 (`0dacd67ff`) | Launched Zapper hung on staging (3 of 5 runs): Drive writes under the store lock. | Drive changes made outside the store lock. |
| 2026-12-15 | #976 (`e3563f669`) | A cloud Zapper never answered: introduction refused by cloud admission (local queueing path), coordinator registration refused on start-time mismatch. | Computer-issued turns admitted like mailbox commands; registration carries the computer's start. |
| 2026-12-16 | #978 (`caa96a0bf`) | Team cloud Zappers could not be managed: Zapper calls used a direct connection that team computers refuse. | All cloud Zapper calls go through the server relay. |
| 2026-12-16 | #981 (`7f4b9c8ea`) | Cloud computer froze after the intro turn plus relay calls (Drive bridge blocked on the main runtime). | Zapper server calls on their own runtime; `spawn_blocking` callers. |
| 2026-12-16 | #984 (`eab761438`) | "Connect Claude for this workspace to run this Zapper on Cloud" with Codex connected. Cloud Zapper resolved its model differently from a cloud chat. | Cloud Zapper coordinator uses the cloud launch resolver. |
| 2026-12-16 | #1005 (`0c18bfaa4`) | Every cloud Zapper create failed with "bad params: Select a cloud computer" (since #914). | `CloudZapperTarget` is the one way a call names its computer; `created_computer` is the one reader. |
| 2026-12-16 | #1006 (`dfd04ff07`) | Empty "Cloud chat" tab, "You no longer have access to this chat.": the launch placeholder had an empty coordinator id, so the computer's first chat opened. | `first_coordinator_chat` names the coordinator for both the engine and the placeholder. |
| 2026-12-16 | #1013 (`2959ff6b7`) | Owner 14:35Z: "why did it start a cloud chat instead … local UI is different from the cloud UI". Also: history error card, answers not sent, duplicate "Agent needs your input", empty chat on start, intermittent "Choose an available Cloud project". | One predicate for Zapper chrome over the conversation in front; cloud answers through the server queue; `cloud_history_not_saved`; "Starting your Zapper…" (cloud path only). |
| 2026-12-16 | #1022 (`213ec8b90`) | Zapper on Claude asked before every call to its own Zuse tools. | `own_tool` exempts the Zapper's own tools. |
| 2026-12-16 | #1017 (`d49a44618`) | Owner 16:13Z: cloud Zapper "can't read code" and "asks permission for stupid stuff". `repositories: []` without `automationsEnabled`; coordinator ran on the cloud chat's access mode. | Checkout registered at start; every Zapper chat runs on Approve for me. |
| 2026-12-16 | #1024 then #1030 (`429481111`) | Coordinator could not read linked repos. #1024 was squash-merged into its stacked base after that base had landed, so it never reached main. | Re-landed as #1030. See wrong-merge-base.md. |
| 2026-12-16 | #1025 (`4e841ea83`) | No cloud Zapper ever started a worker: orchestration sent the thread id as source, refused 403, surfaced as `runtime_authority_fenced`. | Calls made as the coordinator conversation; refusals keep their codes. |
| 2026-12-16 | #1029 (`b7e4832fa`) | Owner 19:38–19:44Z: worker thread listed under Projects, $0.00, empty; left behind after Zapper delete. | Server stamps thread computers; one resolver `zapper_thread_owner`; thread strip; delete removes thread computers. |
| 2026-12-16 | #1031 (`b807f7dc3`) | Worker computer never did its task: thread computer held no Zapper, so `workspace-wait` asked a chat nobody had open and was denied. | Sealed launch carries the thread link; `autonomy::engine_approves` is the one decision. |
| 2026-12-17 | #1035 (`1af4919c9`) | `read_chat` failed on cloud threads; every answered question reported an empty "turn finished"; follow-ups refused `cloud_orchestration_selection_required`. | One `ThreadLink` on the server, one `Zappers::cloud_thread` on the runtime. |
| 2026-12-17 | none merged yet | Owner 03:18–03:21Z after preview.11: deleted Zapper still a chat; starts empty, hello shown only after the owner types; "Agent working…" not the Zapper loader; background-agent panel empty; usage $0.00; stops answering. | Prod evidence: the kickoff ran (introduction processed 03:18:31.9Z, question asked 03:18:45Z, answered 03:19:35Z). The desktop showed nothing until a send because `CloudConversation` attached its live engine only after a send. The owner's "hey" also switched the coordinator from sonnet-5 to opus through the cloud composer's own pick. `swarajbachu/zapper-kickoff-on-start`: the cloud Zapper opens as another computer over its relayed engine, in the local views; `carry_zapper` and `zapper_starting` deleted; "Starting your Zapper…" moved into `TurnActivity::local`; the coordinator runs on the Zapper's model until its chat is listed. Also covered by tests: a question stays up when the owner types instead of answering (as local), a worker thread opens live on its own computer, the front cloud Zapper comes back after a restart through the saved front chat, and a send to a sleeping computer wakes it. Deleted Zappers: `swarajbachu/deleted-zapper-closes-everywhere`. |
| 2026-12-17 | #1041 | Owner 03:17Z on prod (preview.11): deleted cloud Zapper "seo agent" left the Zappers section empty but its tab open, showing the old question card and "Unarchive this thread before connecting." with Reconnect. The delete fenced the computer (gateway 4101), the controller re-read the row as `deleted` and stopped as `Archived`, and #1032's health machine showed every typed stop as "gave up" with Reconnect. `forget_cloud_zapper` cleared the Zapper maps but nothing closed the views. Server side was fine: row `deleted`, sandbox released, deletion phase `deleted`, no thread computers. | One resolver `AppState::conversation_gone` (`state/conversation_end.rs`), fed by Zapper delete (its computer and its threads' computers), the conversation's own row/stop and a coordinator no Zapper lists; `Shell::close_ended_conversations` closes front view, cloud tabs, sidebar thread tabs and the Zapper panel; sidebar, thread rows and recents leave it out. Engine `StopReason::Deleted`; terminal `Observation::Ended`/`Notice::Ended`, never Reconnect. |
| 2026-12-17 | none merged yet | Owner 03:18–03:21Z after preview.11: deleted Zapper still a chat; starts empty, hello shown only after the owner types; "Agent working…" not the Zapper loader; background-agent panel empty; usage $0.00; stops answering. | In flight, uncommitted: `swarajbachu/zapper-kickoff-on-start` (cloud Zapper opened as another computer via its relayed engine, `carry_zapper` deleted) and `swarajbachu/deleted-zapper-closes-everywhere`. |
| 2026-12-17 | none merged yet, found by gate flow 7 | Staging: a cloud Zapper asked for a worker thread recorded it, but the thread stayed on "Thread is starting…" for 7 minutes. The server refused create-thread with `cloud_orchestration_source_config_missing`: the coordinator's turns had all been started by its computer (the introduction, then an answered question), so no message had recorded its settings. The refusal became an update whose coordinator wake was queued locally. The computer refuses local queueing (`cloud_server_command_admission_required`), and that error aborted every supervision pass, so the start was never retried. | `swarajbachu/zapper-threads-start-on-cloud`: `session_config` is the server's one answer for what a conversation runs with. A launched coordinator runs on its launch settings; a registered conversation with no turn still has none. Wakes go through `computer_turn` and `admit_computer_command`, as the introduction does. A failed wake waits for the next pass. |

## Root causes

1. **Two UIs for one product.** The cloud Zapper opened through `CloudConversation`, the cloud chat view, with its own `AppState` that knew no Zappers, no account and no engine. Every Zapper check (`selected_chat_is_zapper_coordinator` in `shell/conversation_strip.rs`, `shell/tabs.rs`, `shell/session_info.rs`, the composer's `zapper_request_ready`, usage in `shell/agent_usage.rs`, the background-work panel) read a state that was false or empty for cloud. #1013 mirrored the Zapper into that state (`carry_zapper`), which fixed the checks it touched but not the ones reading other fields (transcript-driven kickoff, usage, background work).
2. **Two activity adapters.** Local turns come from `TurnActivity::local` and render `Line::Working` (the Zapper animation). Cloud turns come from `turn_activity::cloud`, which labels a running command `Line::Stage("Agent working…")`. "Starting your Zapper…" was added only to the cloud adapter (`shell/cloud_conversation.rs::zapper_starting`), so local and cloud diverged in both directions.
3. **Identity re-derived per entry point.** Which computer a call targets, which conversation is the coordinator, whether a computer or thread belongs to a Zapper, and which model the coordinator runs on were each computed separately by create, open, sidebar, delete, reports and orchestration. Each mismatch was its own bug: #1005, #1006, #943, #1029, #1025, #1035, #984.
4. **Policy keyed on transport.** Access mode, admission, repositories and approvals were decided by "is this a cloud chat" instead of "is this a Zapper chat": #976, #1017, #1031, #1022.
5. **Verification by API, not by the app.** Fixes were proven with server E2E scripts that never ran the desktop path. Several PRs say "not verified on staging" or "desktop not exercised" (#984, #1013, #1029, #1035); the owner found the UI gaps (see verification-gaps.md).

## Fixes that worked / fixes that didn't

Worked:
- **Single owners for identity.** `CloudZapperTarget` (#1005), `first_coordinator_chat` (#1006), `zapper_thread_owner` plus the server stamp (#1029), `ThreadLink` and `Zappers::cloud_thread` (#1035). Each removed a class of mismatch, and each has a test.
- **One policy for every Zapper chat** in the engine: `Zappers::prepare_request` (#1017) and `autonomy::engine_approves` (#1031). The behaviour no longer depends on where the chat runs.
- **Moving work off the transport boundary**: relay calls (#978), own runtime for Drive (#981).

Didn't, or only partly:
- **#1013's `carry_zapper` mirror.** It fixed the chrome predicate but kept the cloud chat view as the host, so the kickoff, loader, usage, background-work panel and "keeps answering" stayed cloud-only. The in-flight branch deletes it.
- **"Starting your Zapper…" in `cloud_conversation.rs`.** It was a cloud-only patch for a cloud-only empty state. It added a third behaviour rather than sharing the local one.
- **Per-symptom PRs** (#1005, #1006, #1013, #1017, #1029, #1031, #1035 in about 30 hours) each closed one surface. The owner reported the remaining ones the next morning.

The fix in flight follows `computers-relay-model`: a cloud Zapper's computer becomes another computer in `crates/ui/src/computers.rs` (`Computers::cloud`, `cloud_key`), and its chat opens in the same views on the same engine calls as a local Zapper. One `AppState` exists per computer, and no Zapper data is mirrored.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| ZAP-1 | Zapper chrome (header, panel, composer, strip) is chosen by "the conversation in front is a Zapper's", never by transport. A cloud coordinator or thread resolves to its Zapper; other chats do not. | `crates/ui/src/state.rs` `cloud_conversations_carry_their_zapper` (rewritten by the in-flight branch) | TESTED |
| ZAP-2 | The coordinator the app opens from a launch is the one the computer creates (same id, name, coordinator chat). | `crates/cloud-runtime/src/zappers.rs` `the_app_opens_the_coordinator_its_launch_creates`; `crates/protocol/src/zappers.rs` `a_zapper_computer_row_is_its_zappers_not_a_chat`; `crates/ui/src/shell/zappers.rs` `a_new_cloud_zapper_opens_the_conversation_its_computer_creates` | ADDED |
| ZAP-3 | Every cloud Zapper call names its computer; the created computer is read from the engine-wrapped reply. | `crates/protocol/src/zappers.rs` `a_cloud_zapper_call_names_a_new_or_known_computer_or_is_refused`, `a_created_zapper_computer_is_read_from_the_engine_wrapped_server_reply` | TESTED |
| ZAP-4 | Zapper computers and Zapper thread computers never list as chats (sidebar, Projects, Activity, saved list). | `crates/ui/src/state/cloud_sidebar.rs` `a_zapper_computer_never_lists_as_a_chat`; `crates/engine/src/cloud/sidebar_cache.rs` `saved_chats_never_hold_a_zapper_computer`; `crates/protocol/src/zappers.rs` `zapper_rows_are_its_computer_or_its_threads_and_never_chats`; `crates/cloud/src/store/zapper_computer_tests.rs` `a_zapper_thread_computer_row_carries_its_zapper_link` | TESTED |
| ZAP-5 | Every Zapper chat (coordinator, local worker, cloud thread computer) runs on the Zapper access policy, whatever the message's access mode. | `crates/engine/src/zappers.rs` `coordinator_turns_run_on_the_zapper_access_policy`; `crates/engine/tests/permission_rules.rs` `a_zapper_thread_computer_runs_on_its_zappers_policy`; `crates/cloud-runtime/src/zappers.rs` `a_thread_computers_launch_names_its_zapper` | TESTED |
| ZAP-6 | A cloud Zapper works in its computer's checkout, whatever `automationsEnabled` says. | `crates/engine/src/rpc/zappers.rs` `a_cloud_zapper_works_in_its_computers_checkout` | TESTED |
| ZAP-7 | A launched Zapper is created once on its computer and introduces itself through admission (exactly one `zapper:<id>` run). | `crates/cloud-runtime/src/zappers.rs` `a_cloud_computer_creates_and_introduces_its_launched_zapper`, `a_launched_zapper_is_created_here_once` | TESTED |
| ZAP-8 | An answer to a cloud Zapper's question is delivered whether or not its engine is attached. | `crates/ui/src/composer.rs` `a_cloud_answer_is_a_respond_input_submit_for_its_session` | TESTED |
| ZAP-9 | The same session events give the same turn line for a local and a cloud Zapper: "Starting your Zapper…" until the first reply, and the Zapper working line (never "Agent working…") while a turn runs. | `a_new_cloud_zapper_opens_on_its_computer_and_reads_starting` in `crates/ui/src/shell/remote_workspaces.rs`: opens a launched cloud Zapper through `open_cloud_zapper_chat` with a fake engine (`CLOUD_ENVIRONMENT` = starting), asserts it is a computer of its own in front and never a sidebar computer, and that `TurnActivity::local` gives the same line as a local Zapper's state: "Starting your Zapper…" before the first reply, none after, and the same `Line::Working` from the session's start while a turn runs. | ADDED |
| ZAP-10 | Worker threads are started, messaged, stopped and read as the coordinator conversation. | `crates/cloud-runtime/src/zappers.rs` `worker_threads_start_message_stop_and_read_on_their_own_computers` | TESTED |
| ZAP-11 | One thread link serves reads, messages and reports; only execution-lane commands report a turn. | `crates/cloud/src/runtime/automations/tests.rs` `zapper_threads_link_to_their_coordinator_and_queue_one_report_per_turn`; `crates/mcp/src/tools.rs` `read_chat_on_a_cloud_thread_returns_its_transcript` | TESTED |
| ZAP-12 | One thread list feeds the strip, Threads tab and Overview, for local and cloud. | `crates/ui/src/shell/zapper_thread_strip.rs` `one_thread_list_orders_marks_and_names_every_zapper_thread` | TESTED |
| ZAP-13 | Zapper Drive and server calls never block the computer's runtime. | `crates/cloud-runtime/src/zappers.rs` `drive_answers_while_every_runtime_worker_is_blocked`, `a_launched_zapper_is_created_while_the_app_polls` | TESTED |
| ZAP-14 | Owners manage team cloud Zappers through the relay; teammates may talk but not manage. | `crates/cloud/src/runtime/admission_batch/tests/zapper_calls.rs` `the_owner_changes_a_team_zapper_through_the_relay_and_a_teammate_is_refused` | TESTED |
| ZAP-15 | A cloud Zapper's coordinator launches on a connected agent, through the same resolver as a cloud chat. | `crates/protocol/src/cloud_launch/tests.rs` `a_default_on_an_unconnected_agent_runs_on_a_connected_one`, `claude_through_a_local_proxy_runs_on_the_connected_claude` | TESTED |
| ZAP-16 | Usage and the background-work panel for a cloud Zapper read its own computer's engine, as they do for a local Zapper. | `a_cloud_zappers_panels_read_its_own_computer` in `crates/ui/src/shell/remote_workspaces.rs`: a cloud Zapper's computer is in front with a fake engine; opening a running background agent streams its transcript from that engine (no "Saved snapshot" stand-in), and the header's Zapper usage reads that engine's cost (1.25), not $0.00. | ADDED |
| ZAP-17 | Deleting a Zapper ends its coordinator and thread conversations everywhere (tabs, sidebar, recents), and deletes its thread computers. | MISSING on main. Client: in-flight `crates/ui/src/state/conversation_end.rs` `a_deleted_or_archived_stop_ends_the_conversation` (branch `swarajbachu/deleted-zapper-closes-everywhere`). Server: extend the PG test `crates/cloud/src/routes/zappers.rs` `deleting_a_cloud_zapper_deletes_its_computer_once` with a stamped `zapper-thread` row and a `zuse_rust_zapper_threads` link, and assert both reach `delete_threads` (see machine-cost.md). | MISSING |
| ZAP-18 | On a computer that runs only admitted commands, a coordinator wake is a `zapper:<id>` turn admitted like the introduction (`computer_turn`, `admit_computer_command`), never the local queue; its updates count as delivered only once admitted. | `crates/engine/src/zappers/supervision.rs` `a_cloud_coordinator_wakes_through_the_introductions_admission` | ADDED |
| ZAP-19 | One coordinator wake that can't go out never stops the supervision pass: other Zappers wake and outbox deliveries continue, and that wake goes out on a later pass. | `crates/engine/src/zappers/supervision.rs` `one_failed_wake_never_stops_the_supervision_pass` | ADDED |
| ZAP-20 | The server has one answer for what a conversation runs with (`session_config`): the latest admitted message's settings, else the launch settings for the computer's first conversation and its launched Zapper's coordinator, else none. A coordinator started by its computer can start threads; an empty registered conversation can't act as an agent. | `crates/cloud/src/runtime/task_commands/sessions.rs` `a_conversation_runs_on_its_latest_message_else_the_launch_it_started_from`; PG `crates/cloud/src/runtime/cloud_orchestration.rs` `source_fences_and_first_session_queue_use_real_encrypted_metadata` | ADDED |
| ZAP-16 | Usage and the background-work panel for a cloud Zapper read its own computer's engine, as they do for a local Zapper. | MISSING. Spec: gpui test in `crates/ui/src/shell/agent_usage.rs` (or next to the in-flight remote_workspaces test). A cloud Zapper's coordinator is in front, and its computer's fake engine answers the usage method with a non-zero chat cost and one background task. Assert the Zapper usage report is requested from that engine (not this computer's) and that `background_work` is 1. Catches "$0.00" and the empty background-agent panel. | MISSING |
| ZAP-17 | Deleting a Zapper ends its coordinator and thread conversations everywhere at once: the conversation in front, its cloud tabs, sidebar thread tabs, sidebar, Zapper thread rows and recents, all through `AppState::conversation_gone`. Its conversations never open again. | `crates/ui/src/shell/ended_conversations.rs` `deleting_a_zapper_closes_its_tabs`, `a_conversation_whose_computer_was_deleted_closes`; `crates/ui/src/state/conversation_end.rs` `deletion_is_final_and_only_archiving_lifts` | ADDED |
| ZAP-18 | A deleted or archived conversation ends in a terminal state: one quiet line, never "Unarchive … / Reconnect", and nothing is watched, retried or woken again. A gateway fence (4101) on a deleted computer stops as `Deleted`, not a retry. | `crates/engine/src/cloud/environment.rs` `a_computer_deleted_under_a_retrying_connection_ends_for_good`; `crates/ui/src/shell/cloud_conversation/availability.rs` `a_deleted_or_archived_computer_ends_without_reconnect`; `crates/ui/src/state/connection_health.rs` `an_ended_conversation_never_offers_reconnect`; `crates/ui/src/state/conversation_end.rs` `a_deleted_or_archived_stop_ends_the_conversation` | ADDED |
| ZAP-19 | Deleting a cloud Zapper deletes its thread computers. | MISSING. Spec: extend the PG test `crates/cloud/src/routes/zappers.rs` `deleting_a_cloud_zapper_deletes_its_computer_once` with a stamped `zapper-thread` row and a `zuse_rust_zapper_threads` link, and assert both reach `delete_threads` (see machine-cost.md). | MISSING |

## Before you touch cloud Zappers, read this

1. Read `internal-docs/cloud-zapper-computers.md` and the memory notes `cloud-zapper-local-parity`, `computers-relay-model` and `architecture-over-patches`.
2. Search for the cloud-only branch before adding one: `rg -n "cloud_zapper|CloudConversation|carry_zapper|hosted_on_cloud_computer" crates/ui/src`. If a Zapper surface has an `if cloud` path, route it through the local primitive instead of patching it.
3. Identity has one owner each. Do not re-derive it:
   - computer for a call: `zuse_protocol::zappers::CloudZapperTarget`
   - coordinator id: `first_coordinator_chat`
   - thread ownership: `AppState::zapper_thread_owner` (desktop), `zapper_thread_of` (server), `Zappers::cloud_thread` (runtime)
   - access policy: `Zappers::prepare_request`, `autonomy::engine_approves`
   - what a conversation runs with, on the server: `task_commands::sessions::session_config`
   - a turn the computer starts by itself: `doc_host::computer_turn`, admitted by `admit_computer_command`
4. Policy belongs to "is a Zapper chat", never to "is a cloud chat". If you write `cloud` next to `approval`, `sandbox`, `repositories` or `admission`, stop.
5. Ship the parity test with the change (ZAP-9 shape): feed the same events to a local and a cloud Zapper, and assert the same view model.
6. Drive it in the real app on staging, side by side with a local Zapper, before you claim it works:
   - create with Runs on: Cloud
   - watch the hello arrive without typing
   - answer its question card
   - see the Zapper working line, the thread strip, usage and the background-work panel
   - delegate a worker and confirm it reports
   - delete the Zapper and confirm every chat and computer goes

   API scripts (`/root/e2e/cloud-e2e.py`) do not exercise the desktop path.
7. Note the deploy order in the PR. Server, runtime and desktop changes ship separately, so state what an older runtime or app does (see version-skew.md and base-runtime-rollouts.md).
8. Build stacked PRs on main, or merge the stack together (#1024 never reached main).

## Related

- [verification-gaps.md](verification-gaps.md): API-only proof missed these desktop bugs.
- [version-skew.md](version-skew.md): server, runtime and desktop halves of each fix ship separately.
- [base-runtime-rollouts.md](base-runtime-rollouts.md): #1029's empty worker was a computer booted during a base rollout.
- [machine-cost.md](machine-cost.md): orphaned Zapper thread computers kept running after delete.
- [slack-delivery.md](slack-delivery.md): Slack-driven cloud Zappers share the coordinator and report paths.
- [runtime-killed-by-agent-work.md](runtime-killed-by-agent-work.md): #981, the Zapper Drive bridge froze the computer.
- [wrong-merge-base.md](wrong-merge-base.md): #1024 was merged into a stale stacked base.
- [reconnect.md](reconnect.md): cloud Zapper conversations ride the cloud chat connection.
- [updates.md](updates.md), [startup-speed.md](startup-speed.md)

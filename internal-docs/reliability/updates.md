# Updates blocking work, or never applying

Cloud runtime and agent CLI updates have failed in both directions: they held
up or broke the user's work, or they silently never reached the computer.

Scope: in-place updates of the cloud runtime (`zuse-cloud-runtime`) and of the
agent CLIs on cloud computers (harness bundles). Desktop app self-updates
follow the same rule (#55: a restart waits for agents and for chats waiting on
the user) but have had no incident in this period. Design:
`internal-docs/cloud-runtime-updates.md`, `internal-docs/cloud-auth-and-harness-updates.md`,
ops `infra/cloud/RUNTIME_RELEASES.md`, `infra/cloud/HARNESS_BUNDLES.md`.

The owner's rule (`updates-never-block-messages`, 2026-12-13): updates run in
the background in every situation, never stall a message, swap only at a safe
boundary, and a failed update leaves the current version serving.

## Symptom (what the user saw)

- A computer worked until it slept, then never started again: "Starting"
  forever or a launch failure on every wake (2026-11-24).
- A computer stayed on an old runtime for weeks; new features said "Update
  computer" or failed (2026-12-10: runtime 0.27.10 forever, a GitHub grant
  every ~15 s, a stuck Restart).
- "The 'gpt-6.3-astra' model is not supported when using Codex with a ChatGPT
  account": the picker offered a model the computer's old Codex did not know,
  because no CLI update had ever been published.
- Team computers never updated at all; their CLI offers sat "in flight" at
  0 bytes for 30 minutes (2026-12-16).
- A first message on wake that could have waited on an update check (the first
  pass of #871 added a 45 s admission gate that could brick cold launches).
- A computer with a question waiting for the user's answer stayed awake
  (15 h, 2026-12-16) and its updates never applied, because "waiting for
  input" counted as an active turn.
- A staged runtime update stayed `staged` while an Intern question waited
  for its answer, until the supervisor was restarted by hand (2026-12-21).

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
| --- | --- | --- | --- |
| 2026-11-12 | #118, #127-#134 | Design and first build of in-place runtime updates (registry, signed releases, root helper, probation rollback). | Baseline; old-runtime CI job added in #128. |
| 2026-11-24 | #351 | Production: a computer updated in place 0.26.0 → 0.26.1 kept serving because the in-place restart exec'd the binary directly and skipped the base's harness gate. After its first sleep without memory every launch failed (120 attempts until the deadline). | Offers respect the base's gate (`HarnessGate`); in-place restart goes through the launcher; root launch repair rolls back a gate-refused update and relaunches. |
| 2026-11-24 | #352 | Same incident class: cold boot installed any staged release (a retired release could still land); a failed resume left the machine running; restore relaunched forever; first-start relaunch budget burned in 4 min so the start deadline never fired. | Staged releases install only after the server confirms; failed resume sleeps the machine; restore and start deadlines. |
| 2026-12-07 | #592 | Test cleanup deleted the guards for both #351/#352 fixes (`a_launcher_started_runtime_restarts_through_the_launcher`, `a_confirmed_staged_release_swaps_once_after_a_cold_start`, `a_withdrawn_offer_discards_the_staged_release`, and others). Behaviour kept, guards gone. | Restored in this ledger (UPD-05, UPD-06). |
| 2026-12-10 | #779 | A computer on a base without `rustHarnessRuntimeCompatibilityVersion` stayed on 0.27.10 forever: the server reported it as current although its gate refused every newer runtime. | Such computers report `runtime_update_requires_recreation`; "Update computer" recreates onto the newest base. The desktop did not yet poll this status (deferred in the PR). |
| 2026-12-12/13 | prod audit (`.context/runtime-and-cli-updates-problem.md`) | 17 of 19 live computers had never been offered a runtime update; 12 attempts stuck in `downloading` forever (expiry covered only awake computers); `zuse_rust_harness_bundles` had 0 rows, so no CLI update had ever shipped. In-place updates had in effect never worked in production. | #871. |
| 2026-12-13 | #871 (first pass) | The first implementation added a 45 s pre-admission gate on wake, forced memory-loss sleeps for staged updates and copy/probe inside the swap boundary; it could brick cold launches. The owner called it a rough draft. | Reworked in the same PR before merge: no admission gate, background download after the first turn, swap only at an idle fence, deadlines for asleep computers, launcher bootstrap on running computers, CLI-aware model availability, staging-only release commands. |
| 2026-12-13 | #895 | #871's migrations 0100-0102 were not in the deploy manifest; the deployed server logged `42P01` in the worker. Delivery unaffected (the mailbox checks the swap table exists). | Registered the migrations; `MigrationManifestTest` fails when a migration file is missing from the manifest. |
| 2026-12-16 | #996 | Team computers' update checks always timed out: the runtime waited a hardcoded 2 s, the server path took row locks with unbounded waits and three authorizations, and the timeout dropped the server's half-done work. A failed check was cached for 10 min. CLI offers sat at 0 bytes. | One authorization, bounded row-lock wait (503 `computer_updates_busy`), whole check within `CHECK_SERVER_BUDGET_MS`; client wait derived from the server budget; failed checks retried after 30 s with backoff; unacknowledged CLI offers expire after `HARNESS_UNACKNOWLEDGED_MS`. Staging: offered to attested in about 11 s. |
| 2026-12-16 | #1033 | An old runtime could fail to read the very update poll answer that would make it current (strict harness half, unknown urgency, strict `CommandAdmissionReceipt`). | Tolerant poll answer; see [version-skew.md](version-skew.md) SKEW-04. |
| 2026-12-16/17 | #1042 | An Intern question nobody answered on prod `workspace_2ed93b9e…`: for 15 h every runtime offer (b899ffe8, 5aa5fabc) expired at phase 0 with 0 bytes, and a staged Codex bundle expired 87 adoption attempts. Root cause: the engine's `is_active` counted `AwaitingInput`, so `EngineActivity::turn_active()` stayed true; `background_gate` looped on it with no maximum, and `harness_updates` needed whole-computer quiescence, so a waiting Claude turn blocked Codex. | `Activity` split into `working` / `agent_working` / `turn_in_flight`. Downloads and staging wait only for working turns, at most `BACKGROUND_GATE_MAX` (30 min); CLI bundles adopt per agent (`try_adopt`, `try_park_for_cli`) once no turn of that agent is working; only the in-place runtime swap waits for turns in flight. The server's CLI swap lease ignores running and waiting commands. Tests: `updates/tests.rs` `a_waiting_turn_never_holds_a_download_and_a_working_turn_holds_the_swap`, `a_download_waits_for_a_working_turn_only_up_to_its_bound`; `harness_updates/tests.rs` `an_agents_update_waits_only_for_its_own_working_turn`; `engine/tests/chat_runtime.rs` `update_boundary_excludes_live_turn_and_replays_message_arriving_during_swap_once` (per-agent assertions); `update_attempts.rs` `review_swap_busy_ignores_update_followers_paused_and_review_queues` (runtime vs CLI lease). The local headless auto-update still waits on `any_active` by design (a local restart would end the waiting turn; nothing is billed). |
| 2026-12-18 | `swarajbachu/sends-survive-runtime-restart` | Prod: a message sent to a cloud Intern about a second after "Restarting into the updated runtime" failed with "The cloud action was not confirmed" and was never admitted. The swap lease (`SWAP_LEASE_MS`, `zuse_rust_update_swaps`) only holds delivery of messages already in the mailbox; this one never reached admission, because the desktop sent it over the computer's relayed gateway link, which the restart closed. See [reconnect.md](reconnect.md) 12-18 and I14. | Messages go straight to the controller and are repeated under one command id until admitted (60 s). The lease stays the one mechanism after admission; the repeat is the one mechanism before it. |
| 2026-12-21 | ZUSE-87, `swarajbachu/runtime-update-applies-while-awaiting-answer` | Prod: on a paying team's computer a staged runtime update never applied while an Intern turn waited on the user's answer; it sat `staged` until someone restarted `zuse-runtime-supervisor` by hand. #1042 had freed downloads, CLI adoption and idle sleep from waiting turns, but kept the in-place swap waiting for every turn in flight (runtime `any_active`, server `SWAP_BUSY_SQL` `waiting-input`), because exec ends the agent that asked. With no bound, an unanswered question held the swap forever. | The swap carries a waiting question instead of waiting for it. `ChatRuntime::try_park_for_update` closes execution and saves each waiting question (`CarriedQuestion`: message id, run request, open request ids) beside the run journal. After the restart, boot recovery settles the reply quietly (no "interrupted" note) and leaves the question open; the task-progress publisher keeps the command `waiting-input` instead of `outcome-unknown`; the answer, delivered by the mailbox during or after the swap, is taken exactly once and resumes the agent's conversation as the same message's next turn. Only a question can be carried: a permission or plan prompt, background work, an undelivered steer or a conversation without a session id still holds the swap (`update_would_interrupt`). The server no longer counts `waiting-input` as busy for the runtime swap lease. Tests: `engine/tests/chat_runtime.rs` `update_carries_a_question_and_its_answer_resumes_the_turn_once`, `a_question_without_a_resumable_conversation_still_holds_the_update`. |
| 2026-12-22 | `swarajbachu/no-rollback-on-unconfirmed-resume` (ZUSE-302) | Prod: two Intern computers (`workspace_d9ba75b9…`, `workspace_e004b2e1…`) were silently rolled back from 0.29.1 to 0.28.6 after a memory resume; the Slack task said "The task could not finish". The worker re-delivers a resume while the phase is `launching`. The first delivery woke the core (`launching` 06:10:08.358, core `ready` 08.613); the re-delivery reached a wake socket the core no longer accepted on while it authorized that wake, so `notify-resume` failed and the supervisor answered `runtime_supervisor_resume_unconfirmed` (08.881). `launch_repair` ran the root rollback after any failed launch, so it replaced the binary under a running runtime. The pin still said 0.29.1, so no offer would ever move the computer back. Every resume of `d9ba75b9` since 0.29.1 hit the race (20:29, 06:10, 06:25). | Rollback only for launcher codes that prove the binary cannot start (`launcher_harness_release_refused`, exit 126/127); every supervisor refusal is retried with the same runtime. A server-made rollback is recorded like a `rolled-back` attestation: the pin follows it, the attempt counts a failure, the next check offers the target again. The wake socket acknowledges re-deliveries while the core is busy (runtime). The supervisor accepts a re-delivery of an operation it already acknowledged (base). |
| 2026-12-22 | ZUSE-303, `swarajbachu/no-message-lost-in-update-swap` | Staging release gate (run 51002144051, flow 11): a new team computer updated in place twice in four minutes (image runtime → 0.29.1 → 0.29.2). The first swap restarted at 07:56:53Z, three seconds after the desktop sent an image message to the team Intern. The message showed, its turn never ran, no reply came; the next message ran. The same "last message queued, no reply" pattern hit model-change steps in earlier runs. | Every boot path treated the planned swap like a crash. A command the previous process had leased and was still admitting (preparing an image) had a receipt with no ACK: `cold_recovery::quarantine_missing_ack` marked it processed and acknowledged it `outcome-unknown` before the engine opened. A command already admitted but never drained had a progress row in `starting`: `task_progress::Publisher::open` retired it as `runtime-process-lost`. Neither had reached an agent. And the staged 0.29.1 stayed ready after the server targeted 0.29.2, so an idle moment installed it and the computer restarted twice. Fix: the successor knows it was started by a planned swap (the swap token, `mailbox::process_start`). Then cold recovery leaves this generation's unacknowledged receipts, the mailbox admits them again under the same id and acknowledges them applied with their lease, and the publisher carries rows whose command nothing claimed (`ChatRuntime::unclaimed`) so the first drain runs them once. A claimed command (the swap fell between drain and turn start) keeps the quarantine. Admission waits out a parked execution boundary within its lease instead of saving `outcome-unknown`. A newer server target withdraws the staged older release from the swap boundary. Every later message also hung (run 51011199625, both attempts): the server's lease long poll keeps running after its client is gone (HTTP/1), so the replaced process's poll could take the next command's lease. Nobody received it; its expiry left `lease-expired-awaiting-fence` for the same generation, and the mailbox stayed fenced until a relaunch. The fenced lease page now names those leases, and the runtime answers each (replays its receipt, or admits a never-received one once). A third gate run (51019633513) saw the image message's execution end `failed`/`unknown` 2 s after it was applied and 3 s before the second swap committed. The outgoing process was 0.29.1, and nothing in the app showed it: the desktop only showed failed turns with a known reason. A failed turn now always shows "Message didn't go through" with Retry, and a test shows that a drain meeting the closed swap boundary leaves the command unclaimed and the successor completes it. |
| 2026-12-24 | `swarajbachu/delete-survives-an-update-check` | Local flows (flow 6): Delete Intern answered "Cloud service is unavailable. Try again." (503 `cloud_database_unavailable`) and the Intern stayed listed. Postgres ended the delete as a deadlock (40P01): the update check wrote the launcher's report on the computer's row, then waited for its owner row; the delete held the owner row and waited for the computer's. | The check takes both rows in the shared order (owner, then computer) and writes after. UPD-27. |
| 2026-12-24 | `swarajbachu/launcher-report-is-always-saved` | Found by reading the code while fixing UPD-27; not seen on a computer. When an update check had nothing to offer, the server dropped the launcher report that came with it. A computer that lost its launcher repair (a cold restore resets that disk) stayed recorded as verified, so the repair skipped it and nothing newer was offered: the app said "Update computer", which recreates it. The same report was also written and dropped again at every check. | The report is saved whether or not there is an offer. While the repair is on its way the update reads as pending and nobody is asked to recreate. UPD-28. |
| 2026-12-24 | `swarajbachu/update-replaces-before-ending-agents` | Found by reading the code while looking into two flaky tests; not matched to a report from a user. An in-place update ended the agents first and then replaced the runtime, whose threads still ran. In between, a run whose question the update carries could see its agent die: it recorded the turn as failed, closed the question, or both, and nothing at start-up repairs that. Measured with the real engine, Claude driver and exec (debug build, machine under load, starting at the update boundary), 1000 updates with a question on screen: 45 questions lost, 40 more turns reported as failed, 23 wrong journal entries only, and 76 runtimes ended instead of being replaced. 41 of those 76 were confirmed: preparing the exec sets SIGPIPE back to its default, and a write to an agent just ended then ends the runtime. For the same reason the old program did not outlive a replacement that could not start (20 of 20). A question asked right before the update was lost every time: the turn counted as waiting up to 120 ms before the transcript had its question. | The order is turned round: the runtime is replaced first, and the program that takes over the process ends the agents first thing in `main`. In between the agents are held (SIGSTOP), because an agent whose input closes at the exec quits by itself and leaves its helpers behind. The whole process tree is held and ended, each process known by its number and start time. Of a terminal only the shell ends, as before; what a person left running behind it goes on. If the new program dies before it ends them, the supervisor does so before the next launch. A replacement that cannot start leaves the old program with its agents, which go on, and SIGPIPE ignored again. The transcript has a question before its turn counts as waiting. No timer and no repair afterwards. With the fix, under the same load: 1000 of 1000 with a question on screen, 1000 of 1000 asked right before, 1000 of 1000 finished turns. UPD-29, UPD-30. |

## Root causes

1. **The base image pinned the runtime.** A base's harness gate refuses any
   runtime version but its own, so offers either skipped those computers or
   would brick the next cold launch. Base, runtime and CLIs were one pinned
   unit, which defeated in-place updates.
2. **Warm paths that skip what a cold launch does.** The in-place restart
   bypassed the gate; cold boot installed staged releases the server no longer
   wanted. Testing on awake computers never exercises a cold launch.
3. **Activity defined in several places, too broadly.** "A turn is active"
   meant working or waiting on the user. Every gate built on it (download,
   adoption, swap, idle sleep) waited on the user, who may never come back.
   The cost lands twice: no update, and a machine that never sleeps.
4. **Unbounded waits.** No deadline for asleep computers' attempts, no bound on
   server row locks, a client timeout unrelated to the server's work, a
   download gate with no maximum. Each turned a slow path into "never".
5. **Release steps never run.** No CLI bundle was ever published; migrations
   were not in the deploy manifest. The code worked; the pipeline did not.
6. **No fleet view.** Nobody could see that 17 of 19 computers had never been
   offered an update until an audit queried the database by hand.
7. **Guards deleted with their bugs forgotten.** The December test cleanup
   removed regression tests whose fixes were still load-bearing.
8. **Ending what a live program still watches.** The update ended the agents
   while the old runtime's threads ran, so whether they noticed was a race.
   Whoever takes over must do the ending.

## Fixes that worked / fixes that didn't

Worked:
- **Gate-aware offers plus launch repair** (#351, #779): computers are offered
  only what their base can cold-launch, and a cold launch that fails on a
  committed update rolls back once and launches the previous runtime. Since
  ZUSE-302 only a failure that proves the binary cannot start rolls back.
- **Server-confirmed staging** (#352): a retired release can never land on a
  cold start.
- **Background download after the first turn, swap at an idle fence with a
  server lease** (#871): messages keep their durable ids through a swap; a
  message arriving during the swap runs once afterwards.
- **Derived timeouts and bounded server work** (#996): the runtime's wait is
  the server's budget plus network; one constant on both sides.
- **Manifest test for migrations** (#895): fails the build instead of the deploy.

Did not work:
- **Rolling back after any failed launch** (#351 until ZUSE-302): a refusal
  from a running runtime (an unconfirmed resume) replaced its binary with a
  weeks-old one, and the pin never followed, so nothing moved it back.
- **Pre-admission update gate** (#871 first pass): made messages wait on
  updates, the exact thing the owner forbade, and could brick cold launches.
- **Forced memory-loss sleep to apply staged updates** (#871 first pass):
  traded a cold start (lost agent warmth) for an update; removed.
- **Caching a failed update check for 10 minutes** (before #996): a single
  timeout blocked updates for the whole interval and the next try hit the
  same wall.
- **"Active" as the gate for every update step** (until #1042):
  correct for the runtime swap only.
- **Waiting for turns in flight before the runtime swap** (until ZUSE-87):
  #1042 kept the swap waiting for a turn parked on a question because exec
  ends its agent. The wait had no bound, so an unanswered question held the
  update forever. A question is now carried across the swap; only state an
  answer cannot bring back holds it.
- **Treating the successor of a planned swap like a crash survivor** (until
  ZUSE-303): boot recovery retired every unfinished command, including ones
  the closed execution boundary had kept from any agent, so a message sent
  just before the swap was lost. Recovery now asks how the process started.

## Invariants

| ID | Invariant | Enforced by | Status |
| --- | --- | --- | --- |
| UPD-01 | The first message after wake runs even when the update check stalls or never answers. | `crates/cloud-runtime/tests/background_update_turn.rs` `first_message_on_wake_completes_while_pending_update_check_is_stalled`; `crates/cloud-runtime/src/mailbox/push_tests.rs` `first_command_after_wake_is_admitted_while_update_status_never_responds` | TESTED |
| UPD-02 | Message during swap: no swap while a turn, an unacknowledged lease or runnable queued work exists; a message arriving during the swap runs exactly once after it. | `crates/engine/tests/chat_runtime.rs` `update_boundary_excludes_live_turn_and_replays_message_arriving_during_swap_once`, `runnable_follow_up_starts_before_any_update_swap`, `pending_doc_run_excludes_update_swap`; `crates/cloud-runtime/src/updates/tests.rs` `mailbox_blocks_a_swap_until_every_lease_is_acknowledged_and_delivered`; `crates/cloud-runtime/src/mailbox/push_tests.rs` `review_consumed_push_during_swap_does_not_wait_sixty_seconds`; `crates/cloud/src/runtime/update_attempts.rs` `review_swap_busy_ignores_update_followers_paused_and_review_queues` (PostgreSQL) | TESTED |
| UPD-03 | Sleep mid-download: an in-flight attempt's deadline moves only with progress, expires while the computer sleeps, and a late report cannot revive it; on wake the old transfer stops and a fresh offer is taken. | `deadlines` in `crates/cloud/src/runtime/admission_batch/tests/update_contracts.rs` (run by `admission_batch::tests::v2_initial_write_is_atomic_under_the_actual_restricted_role`, PostgreSQL); `crates/cloud-runtime/src/updates/tests.rs` `wake_interrupts_old_transfer_and_promotes_fresh_background_offer_only_when_idle` | TESTED |
| UPD-04 | Cold launch after swap: a computer updated in place cold-launches the installed runtime; one whose gate refuses it rolls back once and launches the previous runtime, including after a second update. | `infra/cloud/tests/runtime-update-launch-repair.py` `test_old_base_bootstrap_real_swap_and_cold_launch`, `test_an_incompatible_in_place_update_is_rolled_back_and_launches`, `test_second_update_failed_cold_launch_restores_verified_previous`, `test_unpatched_base_real_swap_cold_failure_restores_previous` | TESTED |
| UPD-05 | A release staged before a cold start never installs on the guest's own say-so; the first offer that still names it swaps it once; a withdrawn offer discards it; a swap already requested keeps its files. | `crates/cloud-runtime/src/updates/tests.rs` `cold_boot_never_installs_an_unconfirmed_staged_release` (existing) and `a_staged_release_installs_after_a_cold_start_only_once_the_server_confirms_it` | ADDED |
| UPD-06 | An in-place restart of a launcher-started runtime goes through the base's launcher (and its harness gate), on root and Home layouts. | `crates/cloud-runtime/src/updates/tests.rs` `an_in_place_restart_goes_through_the_launchers_harness_gate` | ADDED |
| UPD-07 | Rollback: a new runtime that never becomes healthy, or dies during probation, is replaced by the previous one; a boot with the journal mid-swap rolls back. | `crates/cloud-runtime/src/updates/tests.rs` `owned_swap_rolls_back_when_the_new_runtime_never_becomes_healthy`, `root_second_start_in_probation_asks_the_helper_to_roll_back`; `infra/cloud/tests/runtime-update.py` `test_boot_with_journal_in_swapped_rolls_back`, `test_runtime_rollback_request_restores_previous`, `test_probe_failure_fails_and_nothing_is_swapped` | TESTED |
| UPD-08 | A base whose gate refuses newer runtimes is offered only its own version and reports "needs recreation", never "current". | `crates/cloud/src/runtime/runtime_updates.rs` `a_strict_base_is_only_offered_its_own_runtime_version`, `a_computer_pinned_to_a_version_its_base_cannot_launch_is_offered_the_base_back`, `a_strict_base_with_newer_releases_needs_recreation`, `a_base_whose_runtime_is_unregistered_needs_recreation_for_any_release` | TESTED |
| UPD-09 | An update check is answered within the server budget, the runtime waits longer than that budget, and a failed check is retried soon with backoff. | `crates/cloud-runtime/src/updates/checks.rs` `a_failed_check_is_retried_soon_then_less_often`, `a_failed_check_is_asked_again_once_its_retry_is_due`; `crates/cloud/src/runtime/harness_updates.rs` `one_registry_read_still_picks_each_agents_own_target`. No test holds the workspace row lock and asserts the 503 within budget. | TESTED (partial) |
| UPD-10 | A turn waiting for the user's answer never holds a download, a CLI adoption or idle sleep; a download waits for a working turn at most `BACKGROUND_GATE_MAX`. (The in-place runtime swap: see UPD-17.) | `crates/cloud-runtime/src/updates/tests.rs` `a_waiting_turn_never_holds_a_download_and_a_working_turn_holds_the_swap`, `a_download_waits_for_a_working_turn_only_up_to_its_bound`; `crates/cloud/src/runtime/lifecycle/idle/tests.rs` `waiting_for_an_answer_never_keeps_a_computer_awake`; `crates/engine/tests/e2e.rs` `a_question_waiting_for_its_answer_is_not_work_and_survives_a_memory_sleep` | ADDED (#1042) |
| UPD-11 | One agent's CLI update waits only for that agent's working turns. | `crates/cloud-runtime/src/harness_updates/tests.rs` `an_agents_update_waits_only_for_its_own_working_turn`; `crates/engine/tests/chat_runtime.rs` `update_boundary_excludes_live_turn_and_replays_message_arriving_during_swap_once` | ADDED (#1042) |
| UPD-12 | Launcher bootstrap on a running computer fails safe: the old gate stays on failure, retries back off and stop after five, unsupported layouts need recreation. | `crates/cloud/src/runtime/runtime_updates/launcher.rs` `review_launcher_failures_back_off_and_stop_after_five_attempts`; `infra/cloud/tests/runtime-update-launch-repair.py` `test_failed_candidate_verification_preserves_previous_and_old_gate`, `test_upgrade_legacy_gate_then_cold_launch_verified_runtime` | TESTED |
| UPD-13 | Every migration file is applied by deploy. | `infra/cloud/tests/database.py` `MigrationManifestTest.test_every_migration_file_is_in_the_manifest` | TESTED |
| UPD-14 | A computer whose CLI binding is unknown keeps its models offered; one whose CLI is known too old for a model does not offer it. | `crates/cloud/src/runtime/task_commands/catalogs/cli.rs` `creation_and_runs_only_gate_known_cli_dependencies`, `discovery_and_cached_picker_follow_the_computer_even_after_rollback` | TESTED |
| UPD-15 | No live computer goes unoffered: every ready computer on a compatible base is on the channel target or has an attempt from the last day; others show "needs recreation". | MISSING. Fleet query in `infra/cloud/` run after each deploy and on a schedule (e.g. from `/root/deploy-prod.sh`): join `api_cloud_workspaces` (not deleted/archived), `zuse_rust_runtime_updates`, `zuse_rust_update_attempts`, `zuse_rust_harness_bindings` against the channel target; non-zero rows fail the check. Catches the 17-of-19 state and "0 bundles published". Python unit test next to it with a seeded fixture. | MISSING |
| UPD-16 | An expired runtime credential sends no update poll; the poll goes out with the next credential. | `crates/cloud-runtime/src/updates/tests.rs` `an_expired_credential_sends_no_poll_until_a_new_one_is_published` | TESTED |
| UPD-17 | A failed retained launch rolls back an in-place update only when its classified code proves the binary cannot start on the image; supervisor refusals (`runtime_supervisor_resume_unconfirmed`, fenced, busy, repair or recovery in progress) never touch the binary. A server-made rollback moves the pin to the binary that now runs, counts one failure and is offered again at the next check. | `crates/cloud/src/runtime/launch_repair.rs` `only_codes_that_prove_the_binary_cannot_start_roll_back`, `an_unconfirmed_resume_is_retried_without_touching_the_binary`, `a_runtime_that_cannot_be_executed_is_rolled_back`, `an_incompatible_update_is_rolled_back_and_launched_once_more`. Recording (`RuntimeControl::record_launch_rollback`) has no PostgreSQL test yet. | ADDED (partial) |
| UPD-18 | A resume re-delivered while the core handles the first wake is acknowledged: the runtime's wake socket keeps answering until the core resumes, and the supervisor accepts a re-delivery of an operation it already acknowledged. | `crates/cloud-runtime/src/parking.rs` `a_redelivered_wake_is_acknowledged_while_the_core_handles_the_first`; `infra/cloud/tests/runtime-supervisor.py` `test_a_redelivered_wake_the_busy_core_cannot_answer_is_still_accepted` | ADDED |
| UPD-19 | A turn waiting only for the answer to a question never holds the in-place runtime swap: the swap carries the question, nothing in the transcript says the turn failed, the question stays open, and its answer (arriving during or after the swap, delivered any number of times) resumes the agent's conversation exactly once, reported under the message that asked. A wait the answer cannot bring back (permission or plan prompt, background work, undelivered steer, no session id) still holds the swap. The server's runtime swap lease does not count `waiting-input`. | `crates/engine/tests/chat_runtime.rs` `update_carries_a_question_and_its_answer_resumes_the_turn_once`, `a_question_without_a_resumable_conversation_still_holds_the_update`; `crates/cloud-runtime/src/updates/tests.rs` `a_waiting_turn_never_holds_a_download_and_a_working_turn_holds_the_swap`; `crates/cloud/src/runtime/update_attempts.rs` `review_swap_busy_ignores_update_followers_paused_and_review_queues` (PostgreSQL) | ADDED (ZUSE-87) |
| UPD-20 | A message is delivered exactly once across an in-place runtime swap. After a planned swap (the successor holds the swap token), a command the previous process was still admitting is admitted again under its id and acknowledged applied, and a command it admitted that no drain claimed runs once; neither is reported `outcome-unknown`. A claimed command, any command after a crash or cold start, and a lease from an older generation stay quarantined. Admission retries while execution is parked, until its lease ends. A newer target withdraws a staged older release from the swap. | `crates/cloud-runtime/src/mailbox/swap_replay_tests.rs` (`a_command_admitting_at_an_update_swap_is_admitted_again_once`, `back_to_back_swaps_still_deliver_the_command`, `a_cold_start_still_quarantines_an_unacknowledged_command`, `an_older_generation_lease_is_quarantined_even_after_a_swap`, `admission_waits_out_a_parked_boundary_within_its_lease`); `crates/cloud-runtime/src/task_progress.rs` (`a_command_admitted_before_an_update_swap_runs_once_after_it`, `a_command_still_admitting_at_an_update_swap_is_carried_for_its_replay`, `a_command_claimed_before_an_update_swap_stays_quarantined`, `a_command_acknowledged_outcome_unknown_is_not_carried`); `crates/cloud-runtime/src/updates/tests.rs` `a_newer_target_withdraws_the_staged_older_release_from_the_swap` | ADDED (ZUSE-303) |
| UPD-21 | A lease no process received (granted to the long poll of a process an in-place swap had just replaced) never fences the mailbox for good: the fenced lease page names this generation's expired leases with their tokens, and the runtime replays the saved acknowledgment or, with no receipt, admits the command once and acknowledges it under that lease. Each lease is answered once per mailbox run. | `crates/cloud-runtime/src/mailbox/swap_replay_tests.rs` `a_lease_granted_to_a_replaced_process_is_admitted_and_lifts_the_fence`, `an_expired_lease_with_a_receipt_replays_its_acknowledgment`; `crates/cloud/tests/postgres.rs` (fenced page names expired leases) | ADDED (ZUSE-303) |
| UPD-22 | In the computer controller, only a binary that cannot start or fails its local health proof is replaced by the previous version. A resume that was not confirmed, an out-of-memory kill, a provider error, a timeout and an unknown code start the same version again. Applies to computers in `controller` mode; the others run the older code. | `crates/cloud/src/computer/tests.rs` `only_a_binary_that_cannot_run_or_prove_itself_is_replaced_by_the_previous_one`, `a_resume_delivered_again_during_the_first_wake_never_touches_the_binary`, `an_out_of_memory_kill_during_probation_starts_the_same_version_again`, `no_provider_error_and_no_timeout_says_anything_about_a_binary`, `the_older_launch_path_restores_for_the_same_codes` | ADDED (ZUSE-306) |
| UPD-23 | In the computer controller, an update is chosen only for a computer that serves, at a moment the runtime called safe, and never while a sleep is in progress; a sleep never starts during a swap. Applies to computers in `controller` mode; the others run the older code. | `crates/cloud/src/computer/tests.rs` `an_update_waits_for_a_serving_computer_and_a_safe_moment`, `sleep_and_a_swap_are_never_in_progress_together` | ADDED (ZUSE-306) |
| UPD-24 | The server and the supervisor read every computer control command the same way, and refuse a bad one with the same code. | `crates/protocol/src/computer_control.rs` `every_shared_example_reads_the_same_here_as_in_the_supervisor`; `infra/cloud/tests/computer-control.py` `test_every_shared_command_reads_the_same_here_as_on_the_server` (same fixtures) | ADDED (ZUSE-306) |
| UPD-25 | An update carries the order that says when the previous version comes back, and the supervisor alone carries it out: for a binary that cannot run, is refused by the launcher, ends twice before its local proof or stays silent for 60 s. A kill, lack of memory or an outage of our server never restores. While the order is in progress the runtime does not roll itself back. Applies to computers in `controller` mode on a base that announces it. | `infra/cloud/tests/runtime-supervisor.py` `StandingOrderTest` (real processes); `crates/cloud-runtime/src/updates/tests.rs`; `crates/cloud/src/runtime/controller/tests.rs` `an_update_carries_its_standing_order_only_where_the_controller_runs` (PostgreSQL); `crates/cloud/src/computer/shadow_tests.rs` `a_failed_update_is_restored_for_the_same_reasons_only` | ADDED (ZUSE-306) |
| UPD-26 | A computer whose runtime and supervisor do not announce `rust-computer-controller-v1` is run by the older code whatever the rollout says, and goes back to it when what serves no longer announces it. | `crates/cloud/src/runtime/controller/tests/operations.rs` `a_computer_with_an_older_supervisor_is_driven_by_the_older_code`, `a_computer_whose_supervisor_became_older_goes_back` (PostgreSQL) | ADDED (ZUSE-306) |
| UPD-27 | An update check never holds a computer's row while it waits for the owner row, so a Delete at that moment succeeds. | `crates/cloud/src/runtime/admission_batch/tests/harness_updates.rs` (step 7, run by `v2_initial_write_is_atomic_under_the_actual_restricted_role`) | ADDED |
| UPD-28 | A launcher report is saved even when there is nothing to offer, and an unchanged one writes nothing. While the server can still repair the launcher, a newer runtime reads as pending (never "requires recreation"), a message that needs it waits, and any other message runs on the current version. The wait ends with the repair: done, given up after five attempts, or 15 minutes overdue. | `crates/cloud/src/runtime/admission_batch/tests/runtime_updates.rs` `a_lost_launcher_is_repaired_then_updated` (run by `v2_initial_write_is_atomic_under_the_actual_restricted_role`); `crates/cloud/src/runtime/runtime_updates/launcher.rs` `a_repair_is_awaited_only_while_it_can_still_happen` | ADDED |
| UPD-29 | An in-place update replaces the runtime before anything ends its agents, and the new program ends every one it took over before it starts anything (its other commands leave their callers' children alone). A question on screen stays open and is answered once, a finished turn keeps its last words, a replacement that cannot start leaves the old program running with its agent and question, and nothing remains after a hundred updates. Held processes also end when the new program dies first. What runs behind a terminal goes on. | `crates/cloud-runtime/tests/update_replaces_process.rs` `a_question_on_screen_survives_the_update`, `a_finished_turn_keeps_its_last_words_across_the_update`, `an_update_that_cannot_start_leaves_the_old_program_and_its_question`, `nothing_remains_after_a_hundred_updates`; `apps/cloud-runtime/tests/inherited_children.rs` (the shipped program, with `what_runs_behind_a_terminal_goes_on`); `infra/cloud/tests/runtime-supervisor.py` `test_agents_held_for_an_update_end_when_the_new_program_died_first` | ADDED |
| UPD-30 | A turn counts as waiting for an answer only once the transcript has its question. | `crates/cloud-runtime/tests/update_replaces_process.rs` `a_question_asked_right_before_the_update_survives_it` | ADDED |

The owner's four required test areas map to UPD-02 (message during swap),
UPD-03 (sleep mid-download), UPD-04/UPD-06 (cold launch after swap) and
UPD-07 (rollback). All four are covered on main; UPD-10 and UPD-11 are added by #1042, UPD-17 by ZUSE-87.

## Before you touch updates, read this

1. Read `internal-docs/cloud-runtime-updates.md` ("When to swap", "Harness
   gate", "Failure modes") and `internal-docs/cloud-auth-and-harness-updates.md`.
2. Nothing on the message path may wait for an update step. Admission waits
   only through a capability demand update (`demand_runtime_update` in
   `crates/cloud/src/runtime/runtime_updates.rs`), and only for a message the
   old runtime would fail.
3. Use the one definition of activity: the engine's `ChatRuntime`
   (`crates/engine/src/chat_runtime.rs`) and the `Activity` trait in
   `crates/cloud-runtime/src/updates/agent.rs`. Working (streaming, tools)
   is not the same as in flight (also waiting for the user). The runtime
   swap waits only for what it cannot carry (`update_would_interrupt`); a
   question it carries (`try_park_for_update`). Never add a new "busy" query; the server-side swap
   check (`SWAP_BUSY_SQL` in `crates/cloud/src/runtime/update_attempts.rs`) and
   idle sleep (`crates/cloud/src/runtime/lifecycle/idle.rs`, `awake.sql`,
   `idle_deadline.sql`) must agree with it.
4. Every wait needs a bound and a visible outcome: an attempt deadline
   (including asleep computers), a server budget, a client timeout derived
   from it, a maximum for the download gate.
5. Anything that works on a warm restart must also work on a cold launch:
   restart through the launcher (`restart_command` in
   `crates/cloud-runtime/src/updates/mod.rs`), never install staged releases at
   cold boot, keep `previous` for rollback.
6. New migration? Add it to the manifest in `infra/cloud/database.py`.
7. Run the guards: `cargo test -p zuse-cloud-runtime --lib updates::`,
   `cargo test -p zuse-engine --test chat_runtime update`,
   `python3 infra/cloud/tests/runtime-update.py`,
   `python3 infra/cloud/tests/runtime-update-launch-repair.py`, and the
   PostgreSQL suite for `zuse-cloud` once before merge.
8. Drive it on staging before merge (`infra/cloud/UPDATE_ROLLOUT.md`, the
   checklist in #871), with a branch runtime release (#961):
   - send a message while a release downloads, and while it swaps: the reply
     arrives, the message runs once;
   - sleep a computer mid-download, wait past the deadline, wake it: a new
     attempt, the old one failed once;
   - sleep without memory after a swap and cold-start it: the new runtime
     launches; repeat with a release the gate refuses: rolls back and launches;
   - leave a chat waiting on a question: the computer sleeps on its idle
     timer and the update still applies, on an awake computer too; the
     question card stays, and answering it after the swap continues the
     conversation once;
   - publish a CLI bundle and confirm `zuse_rust_harness_bindings` moves.
9. After deploy, query the fleet: runtime current vs target, CLI current vs
   target, attempts stuck in flight (`.context/runtime-and-cli-updates-problem.md`
   has the queries).

## Related

- [version-skew.md](version-skew.md): what an un-updated runtime breaks, and
  the demand update that waits for this machinery.
- [base-runtime-rollouts.md](base-runtime-rollouts.md): bases that pin or lag
  the runtime; new computers start on the base's runtime.
- [machine-cost.md](machine-cost.md): the waiting-for-input gate also kept
  computers awake.
- [runtime-killed-by-agent-work.md](runtime-killed-by-agent-work.md): a killed
  runtime that rejoins goes through the same launcher and journal.
- [verification-gaps.md](verification-gaps.md): updates verified on awake
  computers missed every cold-launch bug.
- [reconnect.md](reconnect.md): a runtime swap must not show a reconnect.

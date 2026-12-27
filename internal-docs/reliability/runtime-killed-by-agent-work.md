# Agent work killing the runtime

Something an agent ran on a cloud computer (a build, a test suite, a `pkill`)
killed the runtime, or the supervisor with it, and nothing brought it back
until the server's backstop slept the computer.

## Symptom (what the user saw)

- "Computer lost this turn" in a cloud chat, usually during a large Rust build
  or test run. The computer stayed awake with `runtime_alive=false` and the
  chat said "workspace runtime unavailable" until the quiet-awake backstop put
  it to sleep, about 18 minutes later. The turn was marked
  `runtime-process-lost`.
- It happened again when the user retried the same work, because the same
  command killed the runtime again.
- On the desktop (earlier, same class): the whole app was killed by
  systemd-oomd because one agent's build used 20+ GB in the app's cgroup.

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-11-17 | #219 | Desktop, Linux: an agent's build ran the machine out of memory and systemd-oomd killed the app's whole cgroup (every chat, the UI and the engine). | #219 (merged 2026-11-17): each agent CLI runs in its own transient user scope (`crates/providers/src/process/scope.rs`), so oomd and the engine's memory watchdog stop only that agent. |
| 2026-12-11 | #811 | A cloud chat lost its turn twice in a row. The agent was running large Rust builds; the kernel OOM killer took the runtime (score 0, same as the build). The supervisor relaunched an exited runtime only during an update rollback. | #811 (merged 2026-12-11): `zuse_cloud_runtime::out_of_memory::maintain` raises `oom_score_adj` to 800 on everything the runtime starts, every 2 s. The runtime keeps 0. Shipped with the next runtime release, not immediately (the production record on 2026-12-11 19:20Z says the runtime with #811 was not yet released). |
| 2026-12-16 | #1019 | Production `workspace_7999…`: an agent ran `cargo test -p zuse-cloud --lib -- --include-ignored`. One ignored test starts `infra/cloud/tests/runtime-repair-bridge.py`, which calls `retire_owned()`. That treated every process in `zuse-runtime-supervisor.service` as its own because the caller (an agent's shell) sat in that cgroup, and SIGKILLed the real supervisor, the runtime, the agent and cargo. 15:55:23 suite start, 15:56:01 gateway socket closed, backstop sleep at 16:13:37. Repeated at 16:30:07 / 16:30:48. `NRestarts=2`. | #1019 (merged 17:43Z): `owned_processes` claims the service's cgroup members only when the caller is the service's top process (its parent is outside the cgroup). Takes effect as soon as a checkout with the fix runs the suite; the base copy follows the next base release. |
| 2026-12-16 | #1026 | Same incident, second half: systemd restarted the killed supervisor, but it came up with no child and waited. The supervisor only launches a runtime when the server asks (create, resume, repair), and the server never asks for an awake computer. A runtime that died while its supervisor lived also stayed down. | #1026 (merged 20:27Z): agent CLIs move into `zuse-agents.slice` system scopes outside the service (`BindsTo` the service, `OOMPolicy=continue`); the supervisor relaunches a runtime killed by a signal (1 s / 5 s / 15 s, at most 3 per 10 min, never during repair, recovery or rollback) and, after its own restart in the same boot, relaunches from a marker; SIGTERM with a bound runtime exits 75 so the unit restarts it; the unit gets `OOMPolicy=continue`, `OOMScoreAdjust=-500`, `RestartForceExitStatus=75`. |
| 2026-12-16 | #1026 (90919575c, fixed in ebe281f61 before merge) | The fix itself broke every first start: the relaunch marker was written into `.runtime-supervision`, which the runtime requires to hold exactly three entries. Caught on staging. | Marker moved to the status directory. See [base-runtime-rollouts.md](base-runtime-rollouts.md). |
| 2026-12-22 | `swarajbachu/fix-question-kill-transcript` (ZUSE-313); found by fast flow 18 (ZUSE-308) on the local stack | A runtime killed in the first second of a new chat never comes back. `adopt()` (`apps/cloud-runtime/src/main.rs`) installs the chat without flushing it, the snapshot is written up to 1 s later (`SNAPSHOT_DEBOUNCE_MS`, `crates/engine/src/workspace_host.rs`), and the supervisor relaunches with `ZUSE_RUNTIME_RETAINED=true`. The runtime then refuses every start with `runtime_retained_history_missing` (`crates/cloud-runtime/src/lifecycle.rs`); after 180 s the computer was still down. | Both sides. `adopt()` writes the chat to disk (`flush_checked()`) before it reports ready. A runtime that still finds its chat missing (a disk from before the fix, or a lost write) recreates it from its stored identity with a note in the chat, and starts (`restore_lost_history`, `crates/cloud-runtime/src/lifecycle.rs`). Flow 18 with `ZUSE_FAULT_KILL_AFTER=0` does not reproduce this: it kills during the second message, long after the snapshot was written. Flow 22 kills as the chat becomes ready. See KILL-13. |
| 2026-12-24 | `swarajbachu/tests-keep-own-agents`; one failed first try in CI against the released runtime 0.29.3 | Tests only. The archive test's agent was ended by signal 15 just after it started. A starting runtime stops everything in `zuse-agents.slice`, and the PostgreSQL tests run several runtimes on one host. On a test machine, with a slower stand-in agent, the archive test failed 10 of 10 times beside other runtimes, 3 of them with the same error in the chat, and 0 of 10 without scopes; the machine's journal shows each stop. That CI's own machine did the same is inferred, not seen. A real computer runs one runtime, which does this before it starts an agent. | Every runtime these tests start runs without agent scopes (`guest_program`), as the loopback computers do since #1259. |
| 2026-12-27 | `swarajbachu/package-installs-never-restart-the-runtime`; production `workspace_7827…` | The agent ran `apt-get install postgresql …`. It brought libc 2.39-0ubuntu8.14, and Ubuntu's `needrestart` restarted every service that used the old one, ours included. The install ended at 01:02:06; at 01:02:07 the supervisor came up again (`runtime_relaunched`, `supervisor-restarted`), and the turn had ended as `failed` / `unknown`. That `needrestart` did it is read from the computer's journal and its install log: other services restarted in the same second. | The runtime writes a rule at every start that `needrestart` leaves units starting with `zuse-` alone (`crates/cloud-runtime/src/package_restarts.rs`). It is in the runtime and not in the base, so computers that exist get it too. Open: a turn cut off this way should say that its computer restarted, not `unknown`. |

How it ships matters for this class: #1026's scopes are in the runtime (in
place update), but the unit changes and the supervisor's relaunch are baked
into the base, and the server embeds `managed-base-install.sh`, so the order is
server deploy, then base bake. Computers on an older base keep the old
supervisor until they are recreated or a new account image is built on the new
base. The production record shows base `zuse-base-13cb1c3c` and runtime
5aa5fabc going out on 2026-12-17 ~03:00Z from main including #1013 to #1035.

## Root causes

1. **Agent work and the runtime shared a fate.** Before #1026 the agent CLI
   and everything it started lived in the supervisor service's cgroup, as
   children of the runtime. A cgroup sweep, `systemctl kill` of "my own unit",
   or an OOM kill decided per cgroup could take the supervisor and runtime
   with it. Before #811 the kernel saw the runtime and a 20 GB build as equal
   OOM candidates.
2. **The repo's own tests run on the computer they test.** Users point agents
   at this repository. Its ignored tests include fixtures that drive the real
   repair code, and that code inferred ownership from "I am in the service's
   cgroup", which is true for every agent shell (#1019).
3. **Nothing relaunched a runtime on an awake computer.** The server launches
   on create, resume and repair; the supervisor launched only when asked. A
   runtime that died between those events stayed dead, and the only safety
   net was the quiet-awake backstop (built to stop cost, not to recover),
   which took about 18 minutes and lost the turn.
4. **Agents run as the task user with passwordless sudo, and Interns run with
   full access by owner decision.** Scopes stop accidental cgroup and OOM
   kills. They do not stop an agent that runs `sudo systemctl stop
   zuse-runtime-supervisor` or `sudo pkill -f zuse`. The relaunch and the
   unit restart are the backstop for those.

## Fixes that worked / fixes that didn't

Worked:
- OOM scores (#811): cheap, no privilege, inherited by children. It makes
  the kernel pick the build. It does not help when the build is killed
  through the cgroup or a signal.
- Ownership by "top process of the service" (#1019): a fixture run from an
  agent cannot claim the supervisor or the runtime.
- Supervisor relaunch plus systemd restart on exit 75 (#1026): a killed
  runtime is back in seconds, retained, and its cold-start recovery reports
  the lost turn as outcome-unknown instead of waiting for the backstop.
- Agent scopes (#1026): an agent's cgroup is no longer the service's cgroup.

Didn't, or only partly:
- #811 alone. The runtime survived OOM, but any other way of dying (the #1019
  sweep, a `pkill`) still left the computer without a runtime.
- #1019 alone. It removed one killer; the next one would have had the same
  18-minute outcome until #1026 added the relaunch.
- Relying on the backstop. It is a cost guard and correctly sleeps the
  computer, but the user sees a lost turn and a dead chat.
- The first version of #1026 broke first start (see above). The relaunch path
  was tested with a fake launcher only; the runtime's own check on the
  supervisor's files was never run against it.

Not verified anywhere yet (named in #1026 as a staging check): real systemd on
a cloud computer, `busctl` over the system bus or the private socket, and
whether `BindsTo` stops agent scopes during the service's own auto-restart.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| KILL-1 | Repair code run from any process that is not the service's top process (an agent's shell, a test fixture) never claims the supervisor, the runtime or other service members. | `infra/cloud/tests/runtime-repair.py::test_a_process_started_inside_the_service_never_claims_the_rest_of_it`, `::test_an_agent_never_claims_agent_scopes_or_the_service` | TESTED |
| KILL-2 | The service's own top process still claims detached members and agent scopes left by a killed predecessor, so a relaunch does not run beside stale agent work. | `infra/cloud/tests/runtime-repair.py::test_the_service_supervisor_still_claims_detached_members`, `::test_the_service_supervisor_claims_agent_scopes_left_by_its_predecessor` | TESTED |
| KILL-3 | A runtime killed by a signal is relaunched retained, with its stored identity. | `infra/cloud/tests/runtime-supervisor.py::test_a_killed_runtime_rejoins_with_its_stored_identity` (fake launcher) | TESTED |
| KILL-4 | A supervisor killed and restarted in the same boot relaunches its runtime; after a reboot it waits for the server. | `infra/cloud/tests/runtime-supervisor.py::test_a_killed_supervisor_restarted_in_the_same_boot_relaunches_its_runtime`, `::test_a_supervisor_started_after_a_reboot_waits_for_the_server` | TESTED |
| KILL-5 | A runtime that exits on its own (0 for pause/repair/capture, an error for fenced/revoked) stays down. | `infra/cloud/tests/runtime-supervisor.py::test_a_runtime_that_exits_on_its_own_stays_down` | TESTED |
| KILL-6 | Relaunches are bounded (3 per 10 min) and never run during repair, recovery, update rollback, or when unbound. | `infra/cloud/tests/runtime-supervisor.py::test_relaunches_are_bounded_and_wait_for_repairs_and_rollbacks`; update watchdog interplay in `::test_root_crash_in_probation_rolls_back_through_the_helper_and_relaunches_once` | TESTED |
| KILL-7 | A supervisor ended by a stray SIGTERM with a bound runtime exits 75, and the unit restarts on 75. | Supervisor side: `infra/cloud/tests/runtime-supervisor.py::test_a_signalled_supervisor_with_a_bound_runtime_asks_to_be_restarted`. Unit side (`RestartForceExitStatus=75` in `infra/cloud/managed-base-install.sh`): MISSING; see KILL-11. | TESTED (supervisor) / MISSING (unit) |
| KILL-8 | Everything the runtime starts is the kernel's first OOM choice; the runtime keeps its own score. | `crates/cloud-runtime/src/out_of_memory.rs::started_work_is_marked_ahead_of_the_runtime`, `::parent_is_read_after_the_command_name` | TESTED |
| KILL-9 | On a cloud computer, agent CLIs get system scopes in `zuse-agents.slice`, bound to the supervisor service, with `OOMPolicy=continue`; outside systemd they stay where they are. | `crates/providers/src/process/scope.rs::system_scopes_sit_in_the_agent_slice_bound_to_the_runtime_service`, `::cloud_runtime_agents_use_the_system_manager_from_its_service`, `::desktop_agents_use_the_user_manager_only`, `::user_scopes_are_unchanged`, `::only_a_cgroup_tree_with_processes_is_occupied` (command shape only, no real systemd) | TESTED |
| KILL-10 | A computer whose runtime is gone never stays awake past the quiet-awake limit, and its turn is settled as `runtime-process-lost`. | `crates/cloud/src/runtime/lifecycle/backstop/tests.rs::regression_guard_no_computer_stays_awake_past_max_quiet` | TESTED |
| KILL-11 | On a real cloud computer from the current base, `kill -9` of the runtime, `kill -9` of the supervisor, and an agent running `kill` on its own cgroup each end with the runtime back online on the gateway within 30 s, the in-flight turn settled outcome-unknown, and the computer not slept. | MISSING. Location: a `runtimeSurvivesAgentWork` step in base certification (`crates/cloud/src/certification.rs`, needs a launched runtime, so it depends on ROLL-2 in [base-runtime-rollouts.md](base-runtime-rollouts.md)), or a staging script run before each base registration. Setup: new staging computer on the candidate base, one long turn running `sleep 120` through the agent. Actions: the three kills in turn. Assert: `ping.childAlive` true within 30 s, `systemctl show zuse-runtime-supervisor -p NRestarts` as expected, agent PID's `/proc/<pid>/cgroup` under `zuse.slice/zuse-agents.slice`, turn outcome `outcome-unknown`, no backstop sleep. Bugs caught: unit file drift (exit 75, OOMPolicy), scopes not created on real systemd, BindsTo stopping agents on restart, the 2026-12-16 incident. | MISSING |
| KILL-12 | The agent slice path is the same in the runtime (`SYSTEM_SLICE`, `retire_stale`) and in repair (`AGENT_SLICE` in `infra/cloud/runtime-repair.py`). | MISSING. Cheapest fix is structural, not a test: have the supervisor pass the slice to both through one environment variable or one constant file. Bug caught: a renamed slice that repair silently stops sweeping, leaving a dead runtime's agents writing to the checkout next to the relaunched one. | MISSING |
| KILL-13 | A runtime killed at any moment after its chat is adopted, including the first second, comes back on relaunch. | `scripts/fast-flows.sh 22` (kills the runtime as its new chat becomes ready); `apps/cloud-runtime/src/main.rs::an_adopted_chat_survives_a_kill_in_the_same_second` (adopting ends with the chat on disk); `crates/cloud-runtime/tests/lost_history.rs` (a start whose chat is missing from disk; its note does not claim a loss it cannot know) | ADDED |
| KILL-14 | A package an agent installs never restarts the supervisor, the runtime or the agent. | `package_restarts::tests::the_rule_is_written_where_the_folder_is_missing_and_replaces_an_older_one` checks that the rule is there; that the system obeys it is only checked by hand | ADDED |

## Before you touch the supervisor, repair, agent spawning or the unit file, read this

- [ ] Anything that kills processes must decide ownership from process
      identity (top of the service, descendants), never from "I am in this
      cgroup". Agents, their shells and this repo's test fixtures all run on
      the same computer.
- [ ] Remember that users run this repository's tests on cloud computers,
      including `--include-ignored`. A fixture that drives real repair,
      supervisor or systemd code must not reach the live ones.
- [ ] If you add a way for the runtime to exit, decide whether the supervisor
      should relaunch it. Signals relaunch; exit 0 and error exits do not.
      Update `watch_runtime` and `test_a_runtime_that_exits_on_its_own_stays_down`.
- [ ] If you change the supervisor's exit codes, change
      `RestartForceExitStatus` / `SuccessExitStatus` in
      `infra/cloud/managed-base-install.sh` in the same PR.
- [ ] If you write new supervisor state, put it in the status directory. The
      runtime rejects unknown files in the data directory on first start; run
      `cargo test -p zuse-cloud-runtime --test identity_storage`.
- [ ] Unit and supervisor changes ship only with a base bake, after the
      server deploy. Old computers keep the old supervisor. Say so in the PR.
- [ ] Before merging, prove it on staging on a real computer: start a long
      turn, kill the runtime, kill the supervisor, and watch the chat recover.
      Fake-launcher tests do not cover systemd, sudo or busctl.
- [ ] Do not lower the runtime's OOM score protection or move agent work back
      into the service cgroup to "simplify" spawning.

## Related

- [base-runtime-rollouts.md](base-runtime-rollouts.md): the #1026 marker that
  broke first start, and why supervisor changes need a base bake.
- [machine-cost.md](machine-cost.md): the quiet-awake backstop that slept
  these computers.
- [updates.md](updates.md): update rollback, which the relaunch must not race.
- [cloud-intern-parity.md](cloud-intern-parity.md): Interns run with full
  access, so they can reach the runtime.
- [verification-gaps.md](verification-gaps.md): fake launchers versus real
  systemd.
- [reconnect.md](reconnect.md)

# Base and runtime rollouts breaking new computers

A new managed base, a new runtime release, or a supervisor change reached new
computers without anyone checking that a brand-new computer could start and
run its first turn on it.

## Symptom (what the user saw)

- A new cloud computer stayed on "Starting" and then went to sleep at the
  start deadline. Nothing reached the chat. (2026-12-16, staging:
  `runtime_storage_boot_artifact_invalid` on every first start.)
- The first message of a new chat failed even though the fix for it had
  already shipped: native GPT said "model unavailable", a credit model failed
  with `managed_inference_http_503`. Follow-up messages a few seconds later
  worked. (2026-12-15, production.)
- A new cloud Zapper never appeared: its computer booted, updated itself, and
  `GET /v1/cloud/workspaces/{id}/zappers` stayed `[]`. (2026-12-15,
  production.)
- A new cloud Zapper's first call, or a first message with files or a
  different access mode, was refused with "This computer needs an update to
  take files or a different access mode. Use Update computer." on a computer
  that was seconds old. (2026-12-16, staging.)
- A computer that had updated in place worked until its first sleep without
  memory, then failed every launch until the deadline. (2026-11-24,
  production.)
- A computer stayed on an old runtime forever and was never offered an update.
  (2026-12-10, production.)

The common thread: what a new computer boots (base image, supervisor, base
runtime, harness gate) is not what the developer tested (the latest runtime on
an already-running computer).

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-11-24 | #351, #352 | An in-place update 0.26.0 to 0.26.1 skipped the base's harness gate. After the first sleep without memory, every cold launch failed (120 attempts) because the base's gate refuses any runtime version but its own. | #351 (merged 2026-11-24): offers respect the base's gate (`HarnessGate`), in-place restart goes through the launcher, launch repair rolls back. #352 (same day): staged releases install only after the server confirms them, failed resumes sleep, restore launch deadline, first-start relaunch budget. |
| 2026-12-07 | #652 | Production `workspace_5a72faaa`: a fresh runtime's first gateway upgrade failed before committing its binding; the server fenced the computer's only runtime and the allocation looped past attempt 400 with no runtime. | #652 (merged 2026-12-07): `lifecycle_enrolled` treats a prepared, negotiated binding as enrolled; enrolled-but-never-online starts fail at 10 min with `cloud_runtime_start_overdue` and sleep. |
| 2026-12-10 | #779 | A computer on a base without `rustHarnessRuntimeCompatibilityVersion` stayed on 0.27.10 forever: the server offered nothing it could cold-launch and said "current". | #779 (merged 2026-12-10): such computers report `runtime_update_requires_recreation`; Recreate moves them to the newest base. Desktop does not show this yet (deferred). |
| 2026-12-11 | #817, #824 | #817 merged before its full CI run finished and removed `EngineProfile::synced`; main could not build the cloud runtime, so no runtime release or base could be cut from main. | #824 (merged 2026-12-11): `EngineProfile::hosted`; cloud tests updated. |
| 2026-12-15 | #937, base 7909f417, #946, #953, base e717daef | Runtime 8ba6785d (#937) went stable while base 800566b2 still baked ede9764a. Every new computer ran its first turn on ede9764a, about 6 s before the in-place update landed. Native GPT first turns failed "model unavailable"; credit first turns failed `managed_inference_http_503`. | Base `zuse-base-7909f417` baking 8ba6785d registered by hand about 16:40Z (prove live failed once on a slow Boxd restore, passed on retry; certify 19/19). #946 (merged 17:20Z) holds credit and native turns for a runtime advertising `rust-managed-inference-v2` / `rust-native-models-v2`. Credit first turns still ended outcome-unknown; #953 (merged 17:53Z) made them wait for the runtime socket, and base `zuse-base-e717daef` baking 68fe4d00 was registered at 18:17Z. Write-up: `internal-docs/base-follows-runtime.md`. |
| 2026-12-15 | #955 | A Zapper computer booted base runtime 8ba6785d, updated in place to d93fbab6 at 17:48:31Z, and kept the bootstrap its first runtime fetched. The bootstrap had left out `zapperLaunch` because the first runtime did not advertise `rust-zapper-launch-v1`, so the Zapper was never created. | #955 (merged 18:32Z): the server sends the sealed launch fields to every runtime; older runtimes ignore them, the runtime they update to reads them. |
| 2026-12-16 | #1011 | For the first ~6 s of a new computer there is no bootstrap receipt, and "no receipt" counted as "advertises nothing". Every new cloud Zapper's first call was refused `cloud_computer_runtime_update_unavailable`; `zuse_rust_mailbox_commands` had zero `zuse.zapper.call` rows ever. | #1011 (merged 16:27Z): `RuntimeCapabilities` judges a computer that has not started by the `bootstrap_capabilities` of the runtime its base boots. |
| 2026-12-16 | #1026 (commit 90919575c, fixed by ebe281f61) | The new supervisor wrote `relaunch.json` into `.runtime-supervision` at spawn. The runtime enrolls a new store only when that directory holds exactly `control.sock`, `supervisor.lock` and `supervisor.json`, so every first start on a base baked with it exited with `runtime_storage_boot_artifact_invalid`. The exit was an error, not a signal, so nothing relaunched it; the computer slept at the start deadline. Caught on staging with a branch base bake before merge. | ebe281f61 (in #1026 before it merged at 20:27Z): the marker moved to the status directory as `.runtime-relaunch.json`; `test_a_launch_leaves_the_runtime_ipc_directory_as_the_runtime_expects` pins the three entries. Base certification was not changed. |

Earlier rollout procedure notes (from the production record): a base build on
2026-12-15 needed a retry because `prove live` hit
`fresh_boot_stopped_image_required` on a slow Boxd restore; base 9d615fed
(runtime d93fbab6) was certified and then never registered because a newer
runtime superseded it within the hour.

## Root causes

1. **Certification never starts a computer the way a user does.**
   `crates/cloud/src/certification.rs` creates one machine from the candidate
   artifact and runs `crates/cloud/src/certification/checks.sh`. Its
   `runtimeAnswers` check is `zuse-cloud-runtime --version`. It checks the
   runtime digest, Claude and Codex binaries, git, Node, sudo, the desktop
   monitor, sleep and resume, and deletion. It never asks the supervisor to
   launch the runtime with a boot token, never bootstraps against a server,
   never enrolls storage and never runs a turn. #94 says so: "Stage 2
   (scripted chat through the API with a test account) is not included yet."
   The `prove live` step (`infra/cloud/managed-base-fresh-boot.py`) stops at
   "the supervisor service is running and answers ping". A base whose
   supervisor breaks the runtime's first start passes both, 19/19.
2. **Runtime release certification runs on an already-running computer.**
   `infra/cloud/UPDATE_ROLLOUT.md` asks for an already running staging
   computer and an operator-supplied `ZUSE_RELEASE_CERTIFY` script. That
   proves an in-place update, not a new computer from a base. A new computer
   first boots the runtime baked into the base and only later updates.
3. **Two programs share an undocumented file contract.** The supervisor
   (Python, baked into the base) writes `.runtime-supervision/` and
   `cloud-runtime-supervision.json`; the runtime (Rust, updated in place)
   validates the exact set of names, modes and JSON keys in
   `crates/cloud-runtime/src/storage/boot.rs`. Neither side's tests read the
   other side's code, so the #1026 marker passed the supervisor's own suite.
4. **Bases lag runtimes by hand.** Bases are rebuilt manually; account images
   are rebuilt on the hourly pass after a base verifies. A runtime can be
   stable for hours while every new computer boots an older one. Anything the
   new runtime fixed is still broken for every first turn unless a capability
   makes the turn wait.
5. **A behaviour change without a capability string.** #937 changed how
   credit and native turns launch without a new capability, so admission had
   no way to know the base runtime could not run them.
6. **State the first runtime fetched outlives an in-place update.** The
   bootstrap is fetched once (the boot token is spent on acknowledgement), so
   fields filtered by the first runtime's capabilities were lost for good
   (#955).
7. **"Not started" was read as "old".** Admission read capabilities only from
   the bootstrap receipt (#1011).

## Fixes that worked / fixes that didn't

Worked:
- Capability gating per billing kind (#946) and judging an unstarted computer
  by its base runtime (#1011). They make admission ask the right question
  without blocking every first turn, which the owner ruled out ("updates never
  block messages", #871).
- Sending sealed launch fields unconditionally (#955). No runtime release
  needed; older runtimes ignore unknown keys.
- Moving the relaunch marker out of the IPC directory (ebe281f61). It was
  found only because the branch was baked into a staging base and a new
  computer was created on it.
- Marking strict-gate bases as needing recreation instead of offering
  releases they cannot cold-launch (#779, after #351).

Didn't, or only partly:
- Hand-baking a new base after each runtime release (7909f417, e717daef). It
  closes the window for one release and depends on someone remembering. The
  `base-follow.py` tool proposed in `base-follows-runtime.md` part 2 is not
  built.
- 19/19 certification. It passed on every base above, including the ones that
  broke first turns, because no check runs a first turn.
- The supervisor-side test added in ebe281f61 pins the supervisor's three
  file names, but it hard-codes the runtime's rule. If the runtime's rule
  changes (a new required key in `supervisor.json`), it still passes. The
  contract test added with this record (ROLL-1) closes that.
- Merging before full CI finished (#817). The cloud job would have caught the
  build break.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| ROLL-1 | A first launch through the real supervisor leaves a data directory the real runtime enrolls a new store in. | `crates/cloud-runtime/tests/identity_storage.rs::a_fresh_supervisor_launch_leaves_a_data_directory_the_runtime_enrolls` (runs `infra/cloud/runtime-supervisor.py serve`, sends a first launch over its `rpc`, then calls `Storage::prepare`; fails on the pre-ebe281f61 supervisor). Supervisor side also pinned by `infra/cloud/tests/runtime-supervisor.py::test_a_launch_leaves_the_runtime_ipc_directory_as_the_runtime_expects`. | ADDED |
| ROLL-2 | Base certification creates a new computer from the candidate and completes a real first start: supervisor launch with a boot token, bootstrap acknowledged, storage enrolled, runtime online on the gateway, one prompt answered. | MISSING. Location: `crates/cloud/src/certification.rs::lifecycle`, a new `firstStart` check after `freshChecks`. Setup: the staging API and a staging test account (the stage 2 #94 deferred). Action: create a computer on the staged candidate through the normal create path, send one message on a model with no credentials needed (or a credit model on staging). Assert: receipt acknowledged, `cloud_runtime_start_overdue` absent, one assistant message within 120 s. Bug caught: the #1026 relaunch marker, any supervisor/runtime file contract break, first-turn failures from a stale base runtime. | MISSING |
| ROLL-3 | Promoting a runtime to stable is preceded by a first start on each verified base it will be updated onto: a new computer boots the base runtime, takes its first turn, updates in place, takes a second turn. | MISSING. Location: the `ZUSE_RELEASE_CERTIFY` step in `infra/cloud/release.py` (today an operator script on an already-running computer). Setup: staging, every verified base. Action: create, first message, wait for the update commit, second message. Assert both turns complete and the bootstrap's sealed fields survive the update. Bugs caught: the 2026-12-15 first-turn failures and #955. | MISSING |
| ROLL-4 | Every billed launch kind names the runtime capability that can run it, and the runtime advertises each one. | `crates/protocol/src/cloud_launch/tests.rs::each_billed_turn_names_its_runtime_capability`, `crates/cloud-runtime/src/identity.rs::every_billed_turn_capability_is_advertised` | TESTED |
| ROLL-5 | The sealed launch fields reach every runtime regardless of what the first runtime advertises. | `crates/cloud/src/runtime.rs::the_sealed_launch_reaches_every_runtime_so_an_update_keeps_it` | TESTED |
| ROLL-6 | A computer whose runtime has not bootstrapped is judged by the runtime its base boots, not as an old runtime. | `crates/cloud/src/runtime/capabilities.rs::a_started_runtime_is_judged_by_its_receipt_alone`; DB case inside `crates/cloud/src/runtime/admission_batch/tests.rs::v2_initial_write_is_atomic_under_the_actual_restricted_role` (via `runtime_updates::exercise`, PostgreSQL) | TESTED |
| ROLL-7 | A base whose harness gate refuses newer runtimes is never offered one in place; it is marked as needing recreation. | `crates/cloud/src/runtime/runtime_updates.rs::a_strict_base_with_newer_releases_needs_recreation`, `::a_compatible_base_never_needs_recreation_for_a_runtime`, `::a_base_whose_runtime_is_unregistered_needs_recreation_for_any_release` | TESTED |
| ROLL-8 | A cold boot never installs a staged runtime the server has not confirmed. | `crates/cloud-runtime/src/updates/tests.rs::cold_boot_never_installs_an_unconfirmed_staged_release` | TESTED |
| ROLL-9 | Main always builds the cloud runtime guest. | `.github/workflows/cloud.yml` job running `scripts/ci-rust.sh cloud` (builds `-p zuse-cloud-guest`). Only a gate if PRs wait for it (#817 did not). | TESTED |
| ROLL-10 | A new stable runtime is baked into a verified base before (or soon after) it becomes what computers update to. | MISSING. Proposal: `infra/cloud/base-follow.py` triggered by `set-state <sha> stable` (`internal-docs/base-follows-runtime.md`, part 2). A check to add meanwhile: the server logs a warning when the default base's runtime is not the newest stable release for more than one hour. | MISSING |

## Before you touch bases, the supervisor or runtime startup, read this

- [ ] Does your change alter any file the supervisor writes under
      `~/.zuse-data` (`.runtime-supervision/*`, `cloud-runtime-supervision.json`)
      or anything `crates/cloud-runtime/src/storage/boot.rs` checks? Run
      `cargo test -p zuse-cloud-runtime --test identity_storage` and
      `python3 infra/cloud/tests/runtime-supervisor.py`. Put new supervisor
      state in the status directory, not the data directory.
- [ ] Does your runtime change alter what a launch can do (models, billing,
      Zapper launch, files)? Add a capability string, require it at admission,
      and extend `each_billed_turn_names_its_runtime_capability`. Without it,
      new computers run the old behaviour for their first turn.
- [ ] Does your server change filter bootstrap fields by the first runtime's
      capabilities? Don't. The runtime it updates to cannot re-fetch them.
- [ ] Before merging a supervisor, base-install or launcher change: bake a
      branch base on staging and **create a new computer on it**. Send a first
      message. A running computer that you updated is not a test of first
      start.
- [ ] Before setting a runtime stable: is there a verified base that bakes it?
      If not, every new computer runs its first turn on the base runtime. Bake
      one, or make sure capabilities hold the turns the old runtime would fail.
- [ ] Do not trust "certify 19/19" as evidence that first start works. Read
      `crates/cloud/src/certification/checks.sh`: it never launches the runtime.
- [ ] After the server deploy that embeds `managed-base-install.sh` changes,
      bake the base; the server must ship first (#1026 ordering).
- [ ] Wait for the full cloud CI job before merging anything that touches
      `crates/engine` or `crates/cloud-runtime` (#817).

## Related

- [version-skew.md](version-skew.md): capability strings, older runtimes
  reading newer servers.
- [updates.md](updates.md): in-place runtime and CLI updates.
- [runtime-killed-by-agent-work.md](runtime-killed-by-agent-work.md): the
  #1026 change that introduced the relaunch marker.
- [cloud-zapper-parity.md](cloud-zapper-parity.md): Zapper launch on new
  computers (#955, #1011).
- [startup-speed.md](startup-speed.md): first-start timing.
- [machine-cost.md](machine-cost.md): start deadlines that sleep a broken
  computer.
- [verification-gaps.md](verification-gaps.md): why certification and API
  tests miss first start.
- [reconnect.md](reconnect.md)

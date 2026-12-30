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
- A new cloud Intern never appeared: its computer booted, updated itself, and
  `GET /v1/cloud/workspaces/{id}/interns` stayed `[]`. (2026-12-15,
  production.)
- A new cloud Intern's first call, or a first message with files or a
  different access mode, was refused with "This computer needs an update to
  take files or a different access mode. Use Update computer." on a computer
  that was seconds old. (2026-12-16, staging.)
- A computer that had updated in place worked until its first sleep without
  memory, then failed every launch until the deadline. (2026-11-24,
  production.)
- A computer stayed on an old runtime forever and was never offered an update.
  (2026-12-10, production.)
- Every new cloud computer's first message on native GPT
  (`chatgpt/gpt-6.1-sol`, paid by the user's ChatGPT connection) failed
  "This model is unavailable. Choose a model from the current catalog." The
  app kept showing the message as running and held later messages behind it.
  (2026-12-17, staging, from about 09:10Z.)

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
| 2026-12-15 | #955 | An Intern computer booted base runtime 8ba6785d, updated in place to d93fbab6 at 17:48:31Z, and kept the bootstrap its first runtime fetched. The bootstrap had left out `internLaunch` because the first runtime did not advertise `rust-intern-launch-v1`, so the Intern was never created. | #955 (merged 18:32Z): the server sends the sealed launch fields to every runtime; older runtimes ignore them, the runtime they update to reads them. |
| 2026-12-16 | #1011 | For the first ~6 s of a new computer there is no bootstrap receipt, and "no receipt" counted as "advertises nothing". Every new cloud Intern's first call was refused `cloud_computer_runtime_update_unavailable`; `zuse_rust_mailbox_commands` had zero `zuse.intern.call` rows ever. | #1011 (merged 16:27Z): `RuntimeCapabilities` judges a computer that has not started by the `bootstrap_capabilities` of the runtime its base boots. |
| 2026-12-17 | runtime 4fe5454d registered on staging (base runtime 5aa5fabc retired 08:58Z); fix in `swarajbachu/first-turn-never-silent` | Staging computers workspace_51ced54e, c3c41116, ad20959e, c22c52d5, dd478b93: about 2.5 s after boot, right after three successful provider grants, the base runtime's first turn logged `run failed to start ... harness=Zuse error=harness protocol error: This model is unavailable`. The runtime update was staged two minutes later (log order), so the update path did not touch the turn. The native model code is identical in both runtimes (`git diff 1af4919c9..83d08ae4c` is empty for `crates/engine/src/harness_models*`, `native_harness`, `crates/cloud-runtime/src/grants*`, `apps/cloud-runtime`), so no capability could have held the turn. The server recorded each `launch:` command `outcome-unknown` with no turn, unreviewed, so it held the conversation. None of the five computers was ever sent a second message. | One PR: the native harness reads a model list that lacks the chosen model once more before refusing (ROLL-13) and logs per-connection inventory failures it used to drop. A refusal before anything reached the model is `HarnessError::NotStarted`, which the engine ends as `failed` / `not_started` instead of unknown (ROLL-12). The server records an older runtime's turnless `launch:` outcome-unknown as a failed first message the app offers Retry for (ROLL-11). Cause: the ChatGPT login died after a plan change and the list never renewed it (root cause 8, ROLL-15). |
| 2026-12-16 | #1026 (commit 90919575c, fixed by ebe281f61) | The new supervisor wrote `relaunch.json` into `.runtime-supervision` at spawn. The runtime enrolls a new store only when that directory holds exactly `control.sock`, `supervisor.lock` and `supervisor.json`, so every first start on a base baked with it exited with `runtime_storage_boot_artifact_invalid`. The exit was an error, not a signal, so nothing relaunched it; the computer slept at the start deadline. Caught on staging with a branch base bake before merge. | ebe281f61 (in #1026 before it merged at 20:27Z): the marker moved to the status directory as `.runtime-relaunch.json`; `test_a_launch_leaves_the_runtime_ipc_directory_as_the_runtime_expects` pins the three entries. Base certification was not changed. |
| 2026-12-19 | base 13cb1c3c (runtime 0.28.0) after stable 0.28.1; fixed by bases 52b080f9 then 16b1c29a (ZUSE-79) | Every new computer, staging and prod, booted 0.28.0 and swapped to 0.28.1 in place about 13 s after boot. The swap dropped the gateway (a visible reconnect), and the 0.28.0 process never registered the Intern's first conversation (`register_sessions`), so an answer to the Intern's first question was refused with `cloud_task_session_not_registered` and the card came back (gate flow 6 failed 8 of 10 times). | Baked 0.28.1 into base 52b080f9 and rebuilt the account images on it in both envs; flow 6 passed first try. The 0.28.5 runtime (#1120) then shipped together with base 16b1c29a, in the order runtime stable → base → account images. Still open: the base follows every stable runtime automatically (internal-docs/base-follows-runtime.md, part 2), and the composer retries a refused answer. |

Earlier rollout procedure notes (from the production record): a base build on
2026-12-15 needed a retry because `prove live` hit
`fresh_boot_stopped_image_required` (ROLL-17); base 9d615fed
(runtime d93fbab6) was certified and then never registered because a newer
runtime superseded it within the hour.
| 2026-12-20 | branch runtime f21d2bca (0.28.6+g3177455bc9f7, #1148, ZUSE-81), registered on staging as `staging` at 16:35Z and retired at 17:05Z | Testing a coordinator fix on staging from its branch before merge. The release gate passed, but it had tested nothing new. The gate's computer booted base 16b1c29a (runtime 0.28.5), and the server answered its update check with `runtime_update_requires_recreation`. The base gate (`HarnessGate::Version`) admits only runtimes of the base's own core version in place, so a 0.28.6 build never reaches a 0.28.5 base. And even an admitted in-place swap lands only after the computer's first turn, while a new Zapper's introduction and an owner message steered into it run in that first turn. | Not a product bug; a verification gap. A branch runtime registered alone cannot prove a fix to first-turn behaviour (introduction, steering into it, launch). That needs a staging base that bakes the runtime and an account image rebuilt on it. The gate reported "passed" either way, so check the computer's update outcome in the api log (`runtime_update_requires_recreation`, or the installed version) before counting a gate run as proof of a runtime change. #1148 was merged unproven on staging, by decision; its proof is gate flows 6 and 7, three times, after the next main runtime and base rollout on staging. |

| 2026-12-20 | ZUSE-79, ZUSE-81, swarajbachu/base-follows-runtime-agy | The rollout carrying #1148 (ZUSE-81) needed a base that bakes it: a 0.28.5 base refuses a 0.28.6 runtime in place (`runtime_update_requires_recreation`), and even an admitted swap lands only after the first turn. Promoting a runtime to stable without such a base was still possible by hand (the 12-15 and 12-19 occurrences). Antigravity (#765) ran on cloud computers only where someone installed `agy`: no base baked it. | Promotion to stable now requires a verified base that boots the runtime (ROLL-10), in the server's operator commands and in `promote.py`. `agy` 1.6.1 is baked into the base, pinned by SHA-512, auto-update off (ROLL-16). Proved on staging with a new base baking the main runtime; see the rollout record on the host. |
| 2026-12-20 | ZUSE-84, swarajbachu/antigravity-in-base-release | Staging base 0c29160f had agy 1.6.1 installed (#1166), but its release listed harness catalogs only for claude, codex and grok, so admission refused every Antigravity chat on it with `managed_base_unavailable_for_agent`. Caught before prod. | The base release now lists an antigravity harness (version and executable digest pinned in `managed-base-install.sh`, curated catalog); the base was rebaked before any prod rollout (ROLL-16). |
| 2026-12-24 | runtime built from 53682b2bb, registered on staging 15:20Z and taken back about 15:25Z | It ran against server fec7152b5, which lacks #1282. The runtime names the model an Intern chose when it creates a thread; that server refuses unknown fields, so every thread an Intern started failed with `runtime_authority_unavailable` (2 of 2). Caught on staging, never on prod. | Rollout order, not code: the server ships first (see the checklist below). The runtime gets no fallback for a server older than itself. |
| 2026-12-26 | certification of base 07490d5c on staging, once; reproduced on 8 of 8 new computers | A good base failed certification with `fresh exit 127: no report`. A new computer reboots to take its plan size. Its shell answers up to a quarter of a second before `/tmp` is mounted, and a file uploaded then is hidden by the mount. The check script was that file. Real starts do other steps first: 88 resized starts that day, none lost its credential. | The check script is uploaded to the disk (`/var/tmp`). |
| 2026-12-27 | base for runtime 3cd0b4cb on staging; also the 2026-12-15 base build and one staging account image on 2026-12-09 | A good base failed its proof: the first start of a restored computer was refused with `fresh_boot_stopped_image_required`. Before an image is saved, the builder's supervisor agrees to stop, and `systemctl stop` followed at once. Python drops its signal handlers as it ends, so a SIGTERM in those milliseconds kills it (40 of 40 at 2 ms). The unit's end is in the captured memory: the capture accepted one ended by a signal, the first start does not. Every image is started once before use, so no user's computer had it. | The capture waits for the supervisor to end before `systemctl stop`, and accepts only what a first start accepts (ROLL-17). A failed proof keeps the refusal's code. |
| 2026-12-30 | software e9e18ccd on staging; app check 52705638999, flow 15, once (the second attempt passed) | A message with a picture woke a sleeping Intern's computer and failed three seconds later as `not_started`, so the Intern never answered. The computer had its ChatGPT sign-in (two grants, `ready`, 08:14:08.4 and 08:14:09.6), but reading ChatGPT's model list failed twice in 1.2 s. No third grant means the sign-in was not refused: the reads failed on the network or with a passing provider error; the computer and its log were deleted, so which one is not known. The server had already admitted the model. | `swarajbachu/model-list-never-blocks-a-message`: ROLL-14. A list that could not be read no longer stops a turn or a request (the request has its own transport retries), and the reason a list request failed is logged. |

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
8. **A second model list that can disagree with the sealed one, and a first
   turn with no way back (2026-12-17).** The server admits a native model
   against the catalog it sealed into the computer. The native harness then
   checks the model again against its own live list
   (`codex/models?client_version=0.177.1`, one fetch per connection, cached
   15 minutes, a failure cached 15 s). That list can lack the model for two
   reasons. A connection whose fetch failed was dropped without a log while
   another connection (the account's Grok sign-in) still listed, which leaves
   an "OK" list without any `chatgpt/` models. Or the provider stopped listing
   the model for that client version, while the server's stored catalog keeps
   it. The 2026-12-17 logs cannot tell these apart: the inventory was never
   logged. Sending a second message on one of those computers would decide
   it: a failure there points at the provider list, success points at the
   first fetch at boot. Whatever the reason, the turn had no way back. The
   harness never read the list again, the engine reported a turn that never
   started as an unknown outcome, and the server held the conversation for
   review of a message that never ran. Runtime registration changes nothing
   this code does: the failing code is the same in both runtimes, and the
   update was staged after the failure.

   **Confirmed cause (owner, 2026-12-17 ~12:00Z):** the ChatGPT plan behind
   the codex connection changed that morning, and the stored ChatGPT login
   stopped working. A turn renews a refused sign-in through an Unauthorized
   grant, but the model list never did: its 401 was cached as a failed fetch.
   On staging the Grok list masked it ("model unavailable"); on prod, with no
   other connection, the turn said only "model_inventory_unavailable", with
   "Waiting for computer…" still under the error. Reconnecting ChatGPT fixed
   prod. The fix: a refused list renews the sign-in once (the server refreshes
   it and marks the connection reconnect-required when it can't), and a
   sign-in that stays refused says "Your ChatGPT sign-in needs to be
   reconnected" (ROLL-15). The exact upstream status was not captured: the
   probe's second message never ran on the new runtime.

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

- A start refusal that says what it is (2026-12-17). `HarnessError::NotStarted`
  lets the engine end a turn that never reached the model as failed, so
  nothing waits on a review and Retry is safe. The server applies the same
  rule to the first message from runtimes that predate it.

Didn't, or only partly:
- Hand-baking a new base after each runtime release (7909f417, e717daef). It
  closes the window for one release and depends on someone remembering. The
  `base-follow.py` tool proposed in `base-follows-runtime.md` part 2 is not
  built; since 2026-12-20 a runtime cannot become stable without the base
  (ROLL-10), so forgetting it blocks the promotion instead of breaking first
  turns.
- 19/19 certification. It passed on every base above, including the ones that
  broke first turns, because no check runs a first turn.
- The supervisor-side test added in ebe281f61 pins the supervisor's three
  file names, but it hard-codes the runtime's rule. If the runtime's rule
  changes (a new required key in `supervisor.json`), it still passes. The
  contract test added with this record (ROLL-1) closes that.
- Merging before full CI finished (#817). The cloud job would have caught the
  build break.
- Capability gating (#946) for the 2026-12-17 failure. It holds a turn only
  when the base runtime lacks code the newer runtime has. Here both runtimes
  ran the same model-resolution code, so there was nothing to gate.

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
| ROLL-10 | A runtime becomes stable only once a verified managed base boots it (`runtime_manifest.manifest.commandAdmission.runtimeSha256`). Every path that sets `stable` refuses otherwise with `runtime_release_stable_requires_base`: `register-runtime-release --state stable`, `set-runtime-release-state`, and `infra/cloud/promote.py` (whose UPDATE re-checks the base, so a base retired meanwhile cannot let it through). Staging, canary and retiring are never held. Rollout order: register the runtime as `staging`, register the base that bakes it, then set the runtime `stable`. | `crates/cloud/src/managed_bases/stable_runtime.rs::a_runtime_becomes_stable_only_once_a_verified_base_boots_it` (PostgreSQL); `infra/cloud/tests/update-promotion.py::test_a_runtime_without_a_verified_base_that_boots_it_never_becomes_stable`. The automatic bake (`base-follow.py`, `base-follows-runtime.md` part 2 tool) is still manual; the gate makes forgetting it impossible. | ADDED |
| ROLL-16 | Every agent CLI a cloud computer can run is baked into the base at one pinned version with its upstream digest, and never updates itself in place: Claude, Codex and Grok through the harness release, Node and Antigravity (`agy`, SHA-512 from Google's release manifest, `~/.local/bin`, `AGY_CLI_DISABLE_AUTO_UPDATE=1`) in `managed-base-install.sh`. No agent login is ever baked. | `infra/cloud/managed-base-install.sh` fails the build on a digest mismatch (`agy_checksum_mismatch`, `agy_executable_mismatch`) or when the task user does not resolve `agy` at the pinned version (`agy_task_user_unexpected`); `managed-base-preparation.py` refuses `.gemini/antigravity-cli`. A CLI the base installs is also listed in the base release, or admission never offers it: `managed-base-release.py candidate` adds the antigravity harness from the installer's `agy_version`/`agy_sha256` with `managed-base-antigravity-catalog.json` (`infra/cloud/tests/managed-base-release.py::test_a_base_that_installs_agy_offers_antigravity`, `crates/cloud/src/managed_bases.rs::a_base_that_lists_the_curated_antigravity_catalog_admits_antigravity`). | ADDED |
| ROLL-11 | A computer's first message (`launch:`) that ends with an unknown outcome before any turn started is recorded as a failed first message with a class the app offers Retry for (`not_started`, or the reported class). It never holds the conversation for review. Runtimes from before ROLL-12 depend on this. | `crates/cloud/src/runtime/task_commands/progress.rs::tests::a_first_message_that_never_started_ends_failed_and_retryable` | ADDED |
| ROLL-12 | A run that fails to start leaves an error entry in the transcript and ends its turn. If the harness says nothing ran (`HarnessError::NotStarted`), the turn ends `failed` (`not_started` unless a more specific class applies). Any other start error ends with an unknown outcome. | `crates/engine/tests/e2e.rs::start_failure_lands_in_the_transcript` (both kinds, the execution fact and the error entry); `crates/engine/src/native_harness/tests.rs::a_model_that_stays_missing_refuses_the_turn_as_not_started` | ADDED |
| ROLL-13 | The native harness never refuses a model on a cached list alone, and never hides why. A list without the chosen model is read fresh once. A provider whose list failed is never masked by another provider's success: it is logged, kept with its code until it loads, and the turn runs without it (ROLL-14). A provider with no sign-in on the computer is named ("No ChatGPT sign-in reached this computer"). A list up to 16 MiB loads (it was 2 MiB). | `crates/engine/src/native_harness/tests.rs::a_model_missing_from_the_cached_inventory_is_read_again_once`, `::a_model_that_stays_missing_refuses_the_turn_as_not_started`, `::a_missing_model_names_why_it_is_missing`; `crates/engine/src/harness_models/tests.rs::a_failed_provider_list_is_named_not_masked_by_another_provider` (a 503 ChatGPT list beside a working Grok list, then a 3 MiB list) | ADDED |
| ROLL-14 | The provider's live model list only supplies limits (context window, compaction). A list that could not be read never stops a turn or a model request: the turn runs on the model's known limits, a list read before stays in use, and the provider decides. Only a list that was read, or a sign-in the provider refused (ROLL-15), can say a model may not run. | `crates/engine/src/native_harness/tests.rs::an_unread_model_list_never_stops_the_turn`; `crates/engine/src/harness_models/tests.rs::an_unread_list_never_stops_a_request` | ADDED |
| ROLL-15 | A model list the provider refuses (401/403) renews the sign-in once, as a turn does, and reads again. A sign-in that stays refused is named ("Your ChatGPT sign-in needs to be reconnected"), even when no list loads, and the server marks the connection reconnect-required. A failed run never shows "Waiting for computer…" under its error. | `crates/engine/src/harness_models/tests.rs` `a_refused_sign_in_is_renewed_once_then_named_for_reconnect`; `crates/engine/src/native_harness/tests.rs` `a_refused_sign_in_asks_for_a_reconnect_even_when_no_list_loads`; `crates/ui/src/shell/cloud_conversation.rs` `a_failed_run_settles_its_message_without_a_reply` | ADDED |
| ROLL-17 | An image is saved only from a supervisor that ended by itself, which is the only state a computer first starts from. | `infra/cloud/tests/runtime-supervisor.py::test_a_builder_that_agreed_to_stop_ends_by_itself_before_its_image_is_saved` | ADDED |

## Before you touch bases, the supervisor or runtime startup, read this

- [ ] Does your change alter any file the supervisor writes under
      `~/.zuse-data` (`.runtime-supervision/*`, `cloud-runtime-supervision.json`)
      or anything `crates/cloud-runtime/src/storage/boot.rs` checks? Run
      `cargo test -p zuse-cloud-runtime --test identity_storage` and
      `python3 infra/cloud/tests/runtime-supervisor.py`. Put new supervisor
      state in the status directory, not the data directory.
- [ ] Does your runtime change alter what a launch can do (models, billing,
      Intern launch, files)? Add a capability string, require it at admission,
      and extend `each_billed_turn_names_its_runtime_capability`. Without it,
      new computers run the old behaviour for their first turn.
- [ ] Does your server change filter bootstrap fields by the first runtime's
      capabilities? Don't. The runtime it updates to cannot re-fetch them.
- [ ] Before merging a supervisor, base-install or launcher change: bake a
      branch base on staging and **create a new computer on it**. Send a first
      message. A running computer that you updated is not a test of first
      start.
- [ ] Before setting a runtime stable: register a verified base that bakes it.
      `set-runtime-release-state ... stable` and `promote.py` refuse without
      one (`runtime_release_stable_requires_base`, ROLL-10). Order: runtime
      `staging` → base verified → runtime `stable` → account images.
- [ ] Adding or bumping an agent CLI in the base? Pin the exact version and
      its upstream digest in `managed-base-install.sh` (or the harness
      release), turn off its self-update, and never bake its login (ROLL-16).
- [ ] Does your harness refuse a turn before anything reaches the model (no
      model, no sign-in, nothing spawned)? Return `HarnessError::NotStarted`
      so the turn ends failed and the message can be sent again. A plain
      `Protocol` error from `run` ends with an unknown outcome and holds the
      conversation for review.
- [ ] Is there a second list that decides whether a turn may run, beside the
      catalog the server sealed? Read it fresh before refusing, and log what
      it was missing. A first turn reads it about 2 s after boot.
- [ ] Do not trust "certify 19/19" as evidence that first start works. Read
      `crates/cloud/src/certification/checks.sh`: it never launches the runtime.
- [ ] Registering a runtime, on staging or prod? **Server first, then
      runtime.** The server refuses request fields it doesn't know, so it must
      contain every protocol change the runtime was built with
      (`git diff <server> <runtime> -- crates/protocol`). A server rollback
      behind a registered runtime breaks the same way: take the runtime back
      first.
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
- [cloud-intern-parity.md](cloud-intern-parity.md): Intern launch on new
  computers (#955, #1011).
- [startup-speed.md](startup-speed.md): first-start timing.
- [machine-cost.md](machine-cost.md): start deadlines that sleep a broken
  computer.
- [verification-gaps.md](verification-gaps.md): why certification and API
  tests miss first start.
- [reconnect.md](reconnect.md)

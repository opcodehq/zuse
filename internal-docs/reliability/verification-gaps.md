# Verification gaps: "verified" by scripts while the real app was broken

Fixes were reported as "verified" or "works on staging" on the strength of scripted API calls, unit tests, health checks or fixture screenshots. Then the owner opened the real desktop app and found the everyday flow broken within minutes.

## Symptom (what the user saw)

- 0.27.0: Cloud was broken for every normal user. The cloud sidebar showed "Showing saved cloud items. Reconnecting…", and Billing showed "Could not load cloud workspaces" or "Checking your plan…". Staging testing had passed.
- 2026-12-15: after being told the fixes were rolled out, the owner hit three broken flows in a row: a credit-model chat, a GPT chat and a cloud Zapper.
- 2026-12-16: five desktop-only bugs, one after another: Zapper "Connect Claude", "Choose a Cloud model", missing credit models, "Can't reach the computer right now", and "bad params: Select a cloud computer". The owner asked: "why the fuck we have bugs every other sec, every other release?"
- 2026-12-17 (the preview.11 night): several production changes were verified only by scripts, and the owner found broken everyday flows within minutes. Cloud Zappers started empty, used the generic working line, and showed an empty background-agent panel (see cloud-zapper-parity.md). The owner then made "Verification means real usage, not scripts" a rule in `AGENTS.md`.

## Occurrences

Dates are UTC from `gh pr view` and the release runs. Owner incidents are from the session memory.

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-11-19 | 0.27.0, fixed by #266 (0.27.1) | Every cloud call failed for a signed-in account without workspace sync, which is the release default. Staging builds run `scripts/run-staging-desktop.sh`, and that script exports `ZUSE_WORKOS_CLIENT_ID`, so the workspace session stood in for the account and staging hid the bug. | #266 routes `AuthRpc` to the assembled engine and adds the test `ready_engine_answers_cloud_calls_with_the_signed_in_account`. Memory rule: release-test on a build with sync off. |
| 2026-11-20 | #290, re-landed in #304 | The PR's fixture screenshot came from a commit that never reached `main`. The evidence described a different tree from the one that shipped. | #304 restored the commit. See wrong-merge-base.md. |
| 2026-12-15 | (owner report) | A credit chat, a GPT chat and a cloud Zapper were all broken after "fixes rolled out". They had been checked with unit tests, CI and "deployed". | Memory rule `verify-e2e-before-reporting`: drive the real flows before reporting. Rule `test-on-staging-before-merge`: prove on staging from the branch. #961 (2026-12-15) lets a runtime release build any branch for staging. |
| 2026-12-16 | #984, #992, #1016, #991, #1005 | Five desktop-only bugs: "Connect Claude" (#984), "Choose a Cloud model" (#992), missing credit models (#992, #1016), "Can't reach the computer" (#991), and "bad params: Select a cloud computer" (#1005, broken on every desktop create since #914). The E2E script `/root/e2e/cloud-e2e.py` calls the server API directly, so it never ran the desktop's own UI or engine code. | Each was fixed individually. A desktop release gate was started. |
| 2026-12-16 | #1007 (`2083d426c`, merged 18:19Z) | Not a bug: the gate. On its first runs it found two failing flows on staging: flow 1, a new computer refusing with `RUNTIME_UPDATE_UNAVAILABLE`, and flow 3, the reconnect strip flapping every 180 ms. | #1009 fixed the flow 3 regression that #991 introduced. This is the first time a desktop flow bug was caught before the owner found it. |
| 2026-12-17 | v0.28.0-preview.11 release run `49959711885` (02:29Z) | The `desktop-gate / gate` job finished as **success** in under a second of flow time. Its log says: "No staging access: set ZUSE_GATE_SSH_KEY (secret DESKTOP_GATE_SSH_KEY) … No flow was tested". `scripts/desktop-release-gate.sh` treats this as infra and exits 0, so every platform published with zero desktop flows run. That same night, production changes verified only by scripts broke everyday flows. | `AGENTS.md` rule: verification means the real app on staging (five everyday flows, with screenshots), one rollout at a time, and roll back first. The gate's infra pass is still open (VER-2). |

## Root causes

1. **The evidence exercised a different code path from the user.** API scripts skip the desktop's `Shell`, `AppState`, picker defaults and engine RPC layer, and that is where all five bugs from 2026-12-16 were. Unit tests cover single functions. Health checks prove only that a process is up.
2. **The staging setup differed from what users run.** The staging launcher turned on workspace sync (0.27.0). The staging account `user_01M0HA…` lacked agent connections and credits, so credit and subscription paths went untested. Branch runtimes could not be put on staging until #961.
3. **"Deployed" or "CI green" was reported as "works".** Nothing in the process forced a real click-through before reporting or merging. Speed pressure pushed toward merge, release, then test on production.
4. **The gate passed when it could not run** (fixed with VER-2). `infra_exit` in `scripts/desktop-release-gate.sh` exited 0 by design, so that a staging outage does not block a release. A missing secret looks the same as an outage, so the gate can pass forever without testing anything (preview.11).
5. **The gate covers less than the rule.** `crates/ui/src/shell/release_gate.rs` drives five flows, but they are not the five everyday flows in `AGENTS.md` (see VER-4). It calls the functions the buttons call in a headless GPUI window. It does not click, take screenshots, or check a server deploy or a version mix.
6. **Several production changes ship at once.** When a flow breaks, nobody can tell which change caused it, and a script-only check of each change says nothing about how they combine.

## Fixes that worked / fixes that didn't

Worked:
- **A gate that runs the real `Shell` and engine against staging** (#1007). Within hours it found a regression from #991 (fixed in #1009) and the new-computer refusal. That is more than the API E2E script ever found.
- **Running the gate with workspace sync off** (`release_gate.rs`, `EngineBootConfig { workos_client_id: None, edge_token: None, … }`). It exercises the account path that broke 0.27.0.
- **Regression tests for the exact shipped bug** (`ready_engine_answers_cloud_calls_with_the_signed_in_account`).

Didn't work:
- **API-level E2E as release proof** (`/root/e2e/cloud-e2e.py`). It passed while all five desktop bugs existed.
- **Testing through `scripts/run-staging-desktop.sh`.** Its sync-on configuration hid the 0.27.0 account bug.
- **Reporting "fixed" after merge and deploy, then testing on production.** This led to the 2026-12-15 and 2026-12-17 incidents.
- **A gate that treats "could not test" as a pass.** On preview.11 it gave a green check with zero flows run.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| VER-1 | No desktop platform publishes unless the desktop gate job succeeded. | `.github/workflows/release.yml`: jobs `linux-x64`, `linux-arm64`, `macos-arm64`, `macos-x64` and `windows-x64` need `desktop-gate` and check `needs.desktop-gate.result == 'success'`. Job `status` names the gate when it held a release back. | TESTED |
| VER-2 | A release gate run that tested zero flows does not count as a pass. When the gate runs for a release (`release.yml` through `workflow_call`, or a `v*` tag), no staging access or a staging outage fails the job and names the missing secret. Manual `workflow_dispatch` runs stay non-blocking. | `scripts/desktop-release-gate.sh` (`ZUSE_GATE_FOR_RELEASE`, set in `.github/workflows/desktop-release-gate.yml`, whose `release` input defaults to true for `workflow_call`). `scripts/test_desktop_release_gate.py`: `test_a_release_without_staging_access_fails_and_names_the_secret`, `test_a_manual_run_without_staging_access_reports_but_does_not_block`, `test_called_workflow_defaults_to_release_mode`, `test_release_does_not_opt_out` (ci.yml "Script tests"). The `DESKTOP_GATE_SSH_KEY` secret must still be added, or every release now fails at the gate. | TESTED |
| VER-3 | The release check signs in the way users do, with workspace sync off. | `crates/ui/src/shell/release_gate.rs`, `EngineBootConfig` with `workos_client_id: None` (comment "Workspace sync stays off"). Regression: `crates/ui/src/state.rs`, `ready_engine_answers_cloud_calls_with_the_signed_in_account`. | TESTED |
| VER-4 | The gate runs the five everyday flows from `AGENTS.md`. | Partly. `release_gate.rs` has `flow_1_new_zapper_on_cloud` (create plus coordinator reply), `flow_2_new_cloud_chat` (covers everyday flow 1), `flow_3_cloud_chat_reconnects` (API restart, part of flow 5), `flow_4_slack_settings` and `flow_5_agent_accounts`. Missing: a local Zapper and a question answered and accepted (flow 2), a Slack @mention and threaded reply (flow 3, flow 4 stops before Slack sign-in), a Zapper worker thread whose transcript is visible and whose result reaches the Zapper (flow 4), and a sleeping computer waking on a new message (flow 5). Spec: add `flow_6_zapper_question_and_worker` and `flow_7_sleeping_computer_wakes` to `release_gate.rs`. The Slack flow needs a staging Slack workspace and bot token, posting through the Slack API and asserting a threaded reply. | MISSING |
| VER-5 | Every production server deploy or runtime promotion is followed by the five flows on production, and rolled back on failure. | Missing. Deploys run through `/root/deploy-prod.sh` (outside the repo), and no gate runs after them. Spec: the deploy script runs `scripts/desktop-release-gate.sh 1 2 3` against production with the owner's account after a deploy, and refuses to mark the deploy done on any `failed`. Bug caught: the preview.11-night production breakage. | MISSING |
| VER-6 | A previously released app still works against the new server and runtime (version mix). | Partly. `.github/workflows/cloud.yml`, job `old-runtime`, runs `scripts/ci-rust.sh cloud-compat` against the releases in `infra/cloud/runtime-compat.json`. It runs only on `workflow_dispatch`, and it skips with a notice when bucket credentials are missing. No check runs an old desktop against a new server. See version-skew.md. | MISSING |
| VER-7 | A "works" report names the flows driven in the real app, with screenshots under `.context/screens/`, and lists script-only checks as **not verified**. | Process rule in `AGENTS.md` ("Verification means real usage, not scripts"). No automated check. Spec: a PR body section "Real app evidence" that lists the flows and screenshots, required by review for PRs touching `crates/cloud*`, `crates/engine/src/rpc/zappers.rs`, Slack or the runtime. | MISSING |
| VER-8 | Branch fixes are proven on staging before merge, not after release. | Process rule (memory `test-on-staging-before-merge`). The tool exists: `cloud-runtime-release.yml` can build any branch for staging (#961). No check enforces it. | MISSING |

## Before you report "verified", merge, release or deploy, read this

- [ ] Which code path does the user take? If your evidence skipped the desktop `Shell`, `AppState` or engine RPC, say "not verified in the app".
- [ ] Drive the real app against staging from the branch: open it, click, type a real message, wait for the reply, answer the question, open the panels. Save screenshots to `.context/screens/`.
- [ ] Run all five everyday flows from `AGENTS.md` for anything touching cloud, Zappers, Slack, the runtime or the server. If one fails, nothing ships.
- [ ] Sign in without workspace sync (not through `run-staging-desktop.sh`'s sync-on setup) when cloud or account code changed.
- [ ] Run `scripts/desktop-release-gate.sh` (or dispatch `desktop-release-gate.yml`). Read the summary table: "infra (not blocking)" means **nothing was tested**, not a pass.
- [ ] Check that the staging account has the connections and credits the flow needs. A flow skipped for lack of setup is not verified.
- [ ] Check the version mix: the previously released app against the new server and runtime.
- [ ] Ship one production change at a time. Drive the flows on production with the owner's account right after. If a flow breaks, roll back first.
- [ ] In the report, list exactly which flows were driven in the real app. Mark everything else **not verified**.

## Related

- [wrong-merge-base.md](wrong-merge-base.md): evidence from a commit that never reached `main`.
- [cloud-zapper-parity.md](cloud-zapper-parity.md): most of the flows the owner found broken.
- [version-skew.md](version-skew.md)
- [reconnect.md](reconnect.md)
- [slack-delivery.md](slack-delivery.md)
- [updates.md](updates.md)
- [base-runtime-rollouts.md](base-runtime-rollouts.md)
- [startup-speed.md](startup-speed.md)

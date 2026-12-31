# Verification gaps: "verified" by scripts while the real app was broken

Fixes were reported as "verified" or "works on staging" on the strength of scripted API calls, unit tests, health checks or fixture screenshots. Then the owner opened the real desktop app and found the everyday flow broken within minutes.

## Symptom (what the user saw)

- 0.27.0: Cloud was broken for every normal user. The cloud sidebar showed "Showing saved cloud items. Reconnecting…", and Billing showed "Could not load cloud workspaces" or "Checking your plan…". Staging testing had passed.
- 2026-12-15: after being told the fixes were rolled out, the owner hit three broken flows in a row: a credit-model chat, a GPT chat and a cloud Intern.
- 2026-12-16: five desktop-only bugs, one after another: Intern "Connect Claude", "Choose a Cloud model", missing credit models, "Can't reach the computer right now", and "bad params: Select a cloud computer". The owner asked: "why the fuck we have bugs every other sec, every other release?"
- 2026-12-17 (the preview.11 night): several production changes were verified only by scripts, and the owner found broken everyday flows within minutes. Cloud Interns started empty, used the generic working line, and showed an empty background-agent panel (see cloud-intern-parity.md). The owner then made "Verification means real usage, not scripts" a rule in `AGENTS.md`.

## Occurrences

Dates are UTC from `gh pr view` and the release runs. Owner incidents are from the session memory.

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-11-19 | 0.27.0, fixed by #266 (0.27.1) | Every cloud call failed for a signed-in account without workspace sync, which is the release default. Staging builds run `scripts/run-staging-desktop.sh`, and that script exports `ZUSE_WORKOS_CLIENT_ID`, so the workspace session stood in for the account and staging hid the bug. | #266 routes `AuthRpc` to the assembled engine and adds the test `ready_engine_answers_cloud_calls_with_the_signed_in_account`. Memory rule: release-test on a build with sync off. |
| 2026-11-20 | #290, re-landed in #304 | The PR's fixture screenshot came from a commit that never reached `main`. The evidence described a different tree from the one that shipped. | #304 restored the commit. See wrong-merge-base.md. |
| 2026-12-15 | (owner report) | A credit chat, a GPT chat and a cloud Intern were all broken after "fixes rolled out". They had been checked with unit tests, CI and "deployed". | Memory rule `verify-e2e-before-reporting`: drive the real flows before reporting. Rule `test-on-staging-before-merge`: prove on staging from the branch. #961 (2026-12-15) lets a runtime release build any branch for staging. |
| 2026-12-16 | #984, #992, #1016, #991, #1005 | Five desktop-only bugs: "Connect Claude" (#984), "Choose a Cloud model" (#992), missing credit models (#992, #1016), "Can't reach the computer" (#991), and "bad params: Select a cloud computer" (#1005, broken on every desktop create since #914). The E2E script `/root/e2e/cloud-e2e.py` calls the server API directly, so it never ran the desktop's own UI or engine code. | Each was fixed individually. A desktop release gate was started. |
| 2026-12-16 | #1007 (`2083d426c`, merged 18:19Z) | Not a bug: the gate. On its first runs it found two failing flows on staging: flow 1, a new computer refusing with `RUNTIME_UPDATE_UNAVAILABLE`, and flow 3, the reconnect strip flapping every 180 ms. | #1009 fixed the flow 3 regression that #991 introduced. This is the first time a desktop flow bug was caught before the owner found it. |
| 2026-12-17 | v0.28.0-preview.11 release run `49959711885` (02:29Z) | The `desktop-gate / gate` job finished as **success** in under a second of flow time. Its log says: "No staging access: set ZUSE_GATE_SSH_KEY (secret DESKTOP_GATE_SSH_KEY) … No flow was tested". `scripts/desktop-release-gate.sh` treats this as infra and exits 0, so every platform published with zero desktop flows run. That same night, production changes verified only by scripts broke everyday flows. | `AGENTS.md` rule: verification means the real app on staging (five everyday flows, with screenshots), one rollout at a time, and roll back first. The gate's infra pass is still open (VER-2). |
| 2026-12-17 | this PR (`swarajbachu/real-usage-gate-flows`) | Not a bug: the gate run locally against staging. On main `9296cf7e6`, flows 1-5 all passed on the first attempt. Of the new flows, 9 passed (no strip through an API restart). 6 failed: the Intern gave no reply after its question was answered. 7 failed: a worker thread stayed on "Thread is starting…". 8 and 10 were skipped because they need owner setup. | Flows 6 and 7 recorded in cloud-intern-parity.md. `scripts/real-usage-check.sh` marks them as known failures so they do not block unrelated branches. |
| 2026-12-22 | ZUSE-308, `swarajbachu/fast-full-tests-on-every-pr` | Not a bug: a gap. The everyday flows ran only against staging, by hand or at a release, so a pull request that broke one was found hours later. | `scripts/fast-flows.sh` runs the same flows against a local full stack on every pull request (VER-9). It does not cover real provider machines, base images, in-place runtime updates on a real computer, real model providers or real Slack: those stay with the staging gate, and a local pass is never "verified". |
| 2026-12-26 | Staging gate flow 14, runs 51956256227 and 51967399010, first of two attempts | Not a bug in the app: the check typed its third message into a permission card that had just opened. The card has no text field, so a person cannot do that; the text counted as a refusal and the message was missing from the chat. | The check answers an open permission card before it types (`Gate::send`), as a person has to. The second time the computer was slow, the card opened after all messages were sent, and nobody pressed Allow while the check waited for the reply: it now does (`Gate::replied`). |
| 2026-12-27 | Gate run `52082056221` on the commit about to be merged | A green check, and 14 of its 17 flows never ran. The staging API did not start again after flow 3 restarted it: a cleanup of old server builds had deleted the folder behind the link `/opt/zuse/cloud/browser-staging`. A gate started by hand reported untested flows and exited 0. | An untested flow fails the gate, whoever started it (VER-2). The staging web files have a folder of their own, outside the releases. |
| 2026-12-30 | #1340 (0.30.1 to 0.30.3), fixed on `zuse/troubleshoot-port-forward` | Every page forwarded from a paired computer was empty. The host builds a new `EngineRpc` for each call and the open tunnels lived on it, so no write found its tunnel. The tests, the one over a real encrypted socket included, used a hand-written service that kept its state between calls. | The tunnels live on `EngineCore`. `a_page_on_this_computers_port_answers_through_the_host` runs a page through `NativeRuntimeHost`, the service real computers run. |
| 2026-12-31 | staging, real app, before `swarajbachu/chat-and-changes-backups` was merged | A chat opened again from a backup of its changes never answered, though every test passed. | Cloud computers have Git 2.43, the tests a newer one. Asked for an object that isn't there, 2.43 ends with an error once anything was fetched; the newer one answers "missing". `saved_checkout.rs` now asks what is there. Only the real computer image shows such a difference. |

## Root causes

1. **The evidence exercised a different code path from the user.** API scripts skip the desktop's `Shell`, `AppState`, picker defaults and engine RPC layer, and that is where all five bugs from 2026-12-16 were. Unit tests cover single functions. Health checks prove only that a process is up.
2. **The staging setup differed from what users run.** The staging launcher turned on workspace sync (0.27.0). The staging account `user_01M0HA…` lacked agent connections and credits, so credit and subscription paths went untested. Branch runtimes could not be put on staging until #961.
3. **"Deployed" or "CI green" was reported as "works".** Nothing in the process forced a real click-through before reporting or merging. Speed pressure pushed toward merge, release, then test on production.
4. **The gate passed when it could not run** (fixed with VER-2). `infra_exit` in `scripts/desktop-release-gate.sh` exited 0 by design, so that a staging outage does not block a release. A missing secret looks the same as an outage, so the gate can pass forever without testing anything (preview.11).
5. **The gate covers less than the rule.** `crates/ui/src/shell/release_gate.rs` drove five flows, but they were not the five everyday flows in `AGENTS.md` (see VER-4; flows 6-10 close most of the gap). It calls the functions the buttons call in a headless GPUI window. It does not click, take screenshots (GPUI's test platform has no renderer on Linux, and `#[gpui::test]` installs none anywhere), or check a version mix.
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
| VER-2 | A gate run in which a flow was not tested does not count as a pass, whoever started it: no staging access, or a staging that breaks half way, fails the job; a missing secret is named. | `scripts/desktop-release-gate.sh`. `scripts/test_desktop_release_gate.py`: `test_a_run_without_staging_access_fails_and_names_the_secret`, `test_a_run_whose_flows_met_a_broken_staging_fails`, `test_release_runs_the_gate` (ci.yml "Script tests"). | TESTED |
| VER-3 | The release check signs in the way users do, with workspace sync off. | `crates/ui/src/shell/release_gate.rs`, `EngineBootConfig` with `workos_client_id: None` (comment "Workspace sync stays off"). Regression: `crates/ui/src/state.rs`, `ready_engine_answers_cloud_calls_with_the_signed_in_account`. | TESTED |
| VER-4 | The gate runs the five everyday flows from `AGENTS.md`. | Partly, added 2026-12-17. `release_gate.rs` flows 1-5 (release gate) plus `release_gate/everyday.rs` flows 6-10, run by `scripts/real-usage-check.sh`: `flow_6_intern_kickoff_and_question` (a new cloud Intern reads as starting at once, never "Agent working…", says hello and asks its question with nothing sent, the answer is accepted and gets a reply: everyday flow 2, cloud half), `flow_7_intern_worker_thread` (a thread starts, its transcript shows while it runs, its result reaches the Intern: everyday flow 4), `flow_8_team_chat_stays_connected` (two minutes with no drop and no strip on a team computer), `flow_9_deploy_shows_no_reconnect` (a staging API restart under an open chat shows no strip at all: everyday flow 5, deploy half), `flow_10_slack_started_chat` (a host-signed `app_mention` replay to `/slack/events`, the chat listed and opened in the app, a reply, then a thread reply: everyday flow 3). Still missing: a local Intern, a sleeping computer waking on a new message (flow 5, wake half), a staging team for flow 8 and the host setup for flow 10 (both skip with "needs the owner" until then), and a version mix. Flows 6-10 are not in the release gate (`release.yml` runs 1-5) until they pass on main. Added 2026-12-21: `flow_11_team_intern` (`release_gate/team_intern.rs`) runs flow 6 in the staging team workspace (`org_01MABWNGXADT1Z4CR1A5HKSG5H`), picked in the sidebar's workspace switcher, then queues a message while the Intern works and presses its row's Send next, sends an image, changes the model and opens the Intern from the Interns icon, failing on "Cloud access ended", "Chat choices unavailable", "Couldn't send" or "The queue changed" at any step. Every team-Intern bug before it slipped through because flows 1-10 only drive the personal workspace. It is in the release defaults (1-5 and 11). Added 2026-12-21 (ZUSE-296): flows 12-17 (`release_gate/owner_scenarios.rs`), the owner's everyday scenarios: a cloud chat's and a cloud Intern's model changed mid-chat with the next turn recorded on the new model (12, 13), a steer delivered into a running turn (14), an Intern's question answered while its computer sleeps, then the wake and the reply (15, the wake half of everyday flow 5), the model picker on a sleeping computer (16) and a queued message sent once by Send next with no stale revision (17). Sleep is the computer menu's Sleep for a chat and `CloudPause` for an Intern's computer. They are in the release defaults (1-5 and 11-17). | ADDED |
| VER-5 | Every production server deploy or runtime promotion is followed by the five flows on production, and rolled back on failure. | Missing. Deploys run through `/root/deploy-prod.sh` (outside the repo), and no gate runs after them. Spec: the deploy script runs `scripts/desktop-release-gate.sh 1 2 3` against production with the owner's account after a deploy, and refuses to mark the deploy done on any `failed`. Bug caught: the preview.11-night production breakage. | MISSING |
| VER-6 | A previously released app still works against the new server and runtime (version mix). | Partly. `.github/workflows/cloud.yml`, job `old-runtime`, runs `scripts/ci-rust.sh cloud-compat` against the releases in `infra/cloud/runtime-compat.json`. It runs only on `workflow_dispatch`, and it skips with a notice when bucket credentials are missing. No check runs an old desktop against a new server. See version-skew.md. | MISSING |
| VER-7 | A "works" report names the flows driven in the real app, with screenshots under `.context/screens/`, and lists script-only checks as **not verified**. | Process rule in `AGENTS.md` ("Verification means real usage, not scripts"). No automated check. Spec: a PR body section "Real app evidence" that lists the flows and screenshots, required by review for PRs touching `crates/cloud*`, `crates/engine/src/rpc/interns.rs`, Slack or the runtime. | MISSING |
| VER-8 | Branch fixes are proven on staging before merge, not after release. | Process rule (memory `test-on-staging-before-merge`). Tools: `cloud-runtime-release.yml` builds any branch's runtime for staging (#961), and `scripts/real-usage-check.sh <ref>` builds any branch's desktop and runs gate flows 1-17 against staging, marking known failures with the change meant to fix them. No check enforces running it. | MISSING |
| VER-9 | Every merge to main runs the everyday flows end to end, with the staging gate's own flow code. A pull request runs them before the merge when it changes Cloud, Interns, sending a message, the server or the flows themselves. | `.github/workflows/fast-flows.yml` running `scripts/fast-flows.sh` (not a required check); its `pull_request` paths are the list. Its limits are in `scripts/acceptance/team-live/README.md`, "The desktop gate's flows on this stack". | ADDED |

## Before you report "verified", merge, release or deploy, read this

- [ ] Which code path does the user take? If your evidence skipped the desktop `Shell`, `AppState` or engine RPC, say "not verified in the app".
- [ ] Drive the real app against staging from the branch: open it, click, type a real message, wait for the reply, answer the question, open the panels. Save screenshots to `.context/screens/`.
- [ ] Run all five everyday flows from `AGENTS.md` for anything touching cloud, Interns, Slack, the runtime or the server. If one fails, nothing ships.
- [ ] Sign in without workspace sync (not through `run-staging-desktop.sh`'s sync-on setup) when cloud or account code changed.
- [ ] Run `scripts/desktop-release-gate.sh` (or dispatch `desktop-release-gate.yml`). Read the summary table: "infra" means a flow was **not tested**, and the run fails.
- [ ] Before merging a branch, run `scripts/real-usage-check.sh <branch>` (see below). "NOT VERIFIED" and "NOT RUN" rows are not passes, and the check takes no screenshots, so it adds to the real-app walk-through and never replaces it.
- [ ] Check that the staging account has the connections and credits the flow needs. A flow skipped for lack of setup is not verified.
- [ ] Check the version mix: the previously released app against the new server and runtime.
- [ ] Ship one production change at a time. Drive the flows on production with the owner's account right after. If a flow breaks, roll back first.
- [ ] In the report, list exactly which flows were driven in the real app. Mark everything else **not verified**.

## Real-usage check of a branch

`scripts/real-usage-check.sh <ref>` checks out `<ref>` in a reused scratch checkout, builds its desktop with the release gate and runs gate flows 1-17 against staging, signed in as the staging owner with workspace sync off.

```sh
ZUSE_GATE_SSH_KEY_FILE=.context/deploy-access/desktop-gate_ed25519 \
  scripts/real-usage-check.sh swarajbachu/my-branch          # every flow
scripts/real-usage-check.sh --flows "2 6" swarajbachu/my-branch
scripts/real-usage-check.sh --strict swarajbachu/my-fix      # known failures count too
```

- The ref's own desktop and gate run; nothing is merged in. A ref cut before flows 6-10 existed runs only its flows 1-5 and reports any of 6-10 asked for as NOT RUN; rebase it onto main for the rest. One run at a time holds the scratch checkout (a second run waits), and a relative `ZUSE_GATE_SSH_KEY_FILE` resolves from where the script was started.
- Every cargo call goes through the shared build slots (`/run/vercel/share/cargo-slot.sh` when present, or `ZUSE_CARGO_SLOT`). The flows run outside the slot. The build uses 4 jobs; a full-width build ran out of memory beside other builds.
- The result table marks each flow as passed, expected failure (a known bug, with the PR or branch meant to fix it), FAILED, or NOT VERIFIED (skipped or infra). It exits 1 on any unexpected failure. Use `--strict` on the branch that claims the fix. A listed failure that passes is reported so it can be dropped from the list in the script.
- Flow 10 needs the staging host to replay Slack events. The gate never holds the signing secret: `scripts/desktop-release-gate/staging-access.py` has a `slack-mention NONCE [THREAD_TS]` verb that signs on the host. Until the owner installs that script as `/root/e2e/desktop-gate-access.py` and writes `/etc/zuse/cloud/staging/slack-gate.json` (`team_id`, `user_id` of a linked member, `bot_user_id`, `channel`), flow 10 reports NOT VERIFIED.

## Related

- [wrong-merge-base.md](wrong-merge-base.md): evidence from a commit that never reached `main`.
- [cloud-intern-parity.md](cloud-intern-parity.md): most of the flows the owner found broken.
- [version-skew.md](version-skew.md)
- [reconnect.md](reconnect.md)
- [slack-delivery.md](slack-delivery.md)
- [updates.md](updates.md)
- [base-runtime-rollouts.md](base-runtime-rollouts.md)
- [startup-speed.md](startup-speed.md)

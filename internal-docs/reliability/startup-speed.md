# Startup speed regressions

Something synchronous gets added to the path between "open Zuse" or "send the first cloud message" and a usable screen. Nothing measures that path in CI, so the slowdown ships unnoticed until the owner feels it.

Status: an investigation into current startup speed is ongoing, separately from this ledger. This file records what is known as of 2026-12-17. Update it when that investigation reports.

## Symptom (what the user saw)

- The desktop app sat on the "Opening Zuse" splash and then "Loading account…" for several seconds before the window became usable. That was 4.1 s in the #782 reproduction, with a slow login shell and duplicate agent CLIs on PATH.
- The desktop idled at about 29% CPU with 20 chats open, because the window re-rendered about 64 times a second (#188).
- Beachballs and UI stalls on macOS: fsync on the main thread, PTY decoding on the main thread, GPU initialisation blocking the UI thread (#890, #931).
- The sidebar's Get started checklist blinked in and out while the cloud sidebar reloaded after launch (#1014). It looked like an app that had not finished loading.
- First cloud message: Send to first agent activity took 22 to 30 s on staging in November (p95 29.6 s against a 5 s target). A computer that enrolled slowly was launched three times in 5 s and then asked for authorization (#527). A new computer's first credit-model turn said "This model is unavailable" because it arrived before the runtime socket (#953).
- A cloud message could wait on a runtime or CLI update. The first version of #871 put a 45 s pre-admission gate on the message path.

## Occurrences

Dates are UTC merge dates from `gh pr view`.

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-10-27 | `internal-docs/performance-baseline.md` | Switching to a large chat took 1.7 to 2.3 s with 10,000-message chats. | Speed-prioritised history opening. Now 262 ms median in the doc's diagnostic. |
| 2026-11-02 | `internal-docs/cloud-prepared-startup-verification.md` | Prepared cloud startup: Send to Codex `turn/start` took p50 24.5 s and p95 29.6 s. One trace made 165 SQL statements before guest launch. | Batched admission (`cloud-admission-latency.md`: 2.9 s down to roughly 0.3 to 0.5 s per admission). The full start is still not accepted against the 5 s target. |
| 2026-11-14 | #188 | Idle re-render loop on chats dated ahead of the local clock: 62 to 70 re-renders per second and about 29% CPU. | The seen stamp never lands before `last_message_at`. Measured in `internal-docs/desktop-benchmark.md`: about 1% CPU afterwards, 0.60 s open-to-ready on warm relaunch. |
| 2026-11-20 | #284 | Cloud start could hang forever on an unknown provider outcome. | Definite failures re-dispatch, unknown outcomes resolve, and the user sees a failure after a deadline. |
| 2026-12-02 | #527 | A runtime that enrolled slowly was relaunched and fenced itself. Sends were refused because of the computer's state. | Launch once, wait for enrollment, never refuse a send because of the computer's state. |
| 2026-12-10 | #782 (`2306b8f2f`) | The desktop window waited on engine assembly, which resolved every agent CLI synchronously: a login-shell PATH snapshot of up to 5 s, plus `--version` on duplicates. 4145 ms from launch to ready. The PR found the same 4.1 s before #717, so it was older than the suspected change. | CLI probes run off the startup path, and listener restore is spawned. 73 ms from launch to ready. Added `boot_timing` phase logging and a `slow startup phase` warning above 250 ms. |
| 2026-12-13 | #871 (`527e60472`) | Runtime and CLI updates could leave a first turn waiting indefinitely. The first pass added a 45 s pre-admission gate (owner: a rough draft). | The merged version removed the gate. Updates download and prepare in the background and swap at an idle boundary. |
| 2026-12-13 | #890 (`452378f5b`) | Main-thread beachballs, window-wide redraw storms, and battery drain from polling. | Background decoding, `fsync` removed from the main thread, panes stream only while visible. No startup timing was measured. |
| 2026-12-15 | #931 | `pollster::block_on(Gpu::new())` on the UI thread. A 24 MiB background image was decoded on the main thread. | `try_available()` does not block. Decoding moved to the background executor. No startup timing was measured. |
| 2026-12-15 | #953 (`07b709196`) | The first credit turn on a new computer failed because the runtime socket had not attached yet. | Wait up to 20 s for the socket, with a clear retry message. |
| 2026-12-16 | #1014 (`eeee27af4`) | The setup checklist hid while the sidebar reloaded, so the screen flickered during load. | Keep drawing the last tasks while their signals reload. |
| 2026-12-25 | `swarajbachu/web-app-fast-loading` | The hosted web app took about 4.5 s to show a sleeping cloud chat and 1.8 s to return to one just left. Every click loaded the whole app again in a frame, with its own sign-in check, socket and account read, and then waited for the computer. A reload did the same for the page. Each wait had the same full-screen loader. | One connection for the page, which its chat frames work over; the lists and account of the last visit draw first; a chat shows its server-saved messages before its computer answers; recent chats stay loaded. Over a 230 ms line: 0.3 s and under 0.02 s. |

## Root causes

1. **Work on the critical path that nobody sees.** Engine assembly, which the desktop window waits for, collected blocking calls: shell PATH snapshots, `--version` probes, `tailscale serve/status`, and GPU initialisation. Each looked cheap where it was written.
2. **No wall-clock budget in CI.** CI checks correctness only. `native-compile.yml` runs the binary with a 30 s "warm startup" timeout, and `prebuild.yml` checks that the Intel build starts. Both catch a crash or hang, not a slowdown from 0.1 s to 4 s.
3. **Developer machines hide the slow inputs.** The #782 delay needed a slow login shell and duplicate CLI installs. Fresh sandboxes and CI have neither.
4. **The cloud start is a chain of serial steps across processes:** admission SQL, allocation, provider create, bootstrap, enrollment, socket attach, CLI readiness. Each hop added waits or retries without one end-to-end budget. Updates and readiness checks were put on the message path to be safe.
5. **Loading states that are redrawn rather than held** (#1014) make a fast start look slow.

## Fixes that worked / fixes that didn't

Worked:
- **Moving discovery off the startup path and instrumenting it** (#782). Startup dropped from 4145 ms to 73 ms. `boot_timing` now logs `engine boot phases total_ms=…`, and a `slow startup phase` warning names any step over 250 ms in the user's own log (`crates/engine/src/boot_timing.rs`). The desktop logs `engine attached` with `ms` (`crates/ui/src/state.rs`).
- **Structural tests that fail when a probe returns to construction**: `a_slow_installed_probe_does_not_block_registration` and `construction_never_probes_installed_agents`. On the old code they failed by timeout and by probe count.
- **Removing waits from the message path** (#871 final, #527) instead of making them shorter.

Didn't work, or not proven:
- **Big performance PRs without before and after startup numbers** (#890, #931). They list many changes but no launch-to-ready measurement, so whether they made startup faster or slower is unknown.
- **One-off benchmarks.** `desktop-benchmark.md` (November) and `performance-baseline.md` are single-machine snapshots. Nothing reruns them, so a regression after them is invisible. `performance-baseline.md` also notes an unexplained 8 to 10 s headless IPC readiness on the Mac that was never investigated.
- **A gate on the message path** (#871 first pass, 45 s). It traded a rare failure for a common delay.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| START-1 | Registering harnesses never waits on an installed-agent probe. | `crates/engine/src/registry.rs`, `a_slow_installed_probe_does_not_block_registration` | TESTED |
| START-2 | Constructing the harness update coordinator runs no CLI probes. | `crates/engine/src/harness_updates.rs`, `construction_never_probes_installed_agents` | TESTED |
| START-3 | Startup phase timing adds up, so the `engine boot phases` line can be trusted. | `crates/engine/src/boot_timing.rs`, `phases_are_consecutive_and_sum_to_the_total`. This tests the accounting only, not the speed. | TESTED |
| START-4 | Headless engine launch to IPC ready stays under 1 s with a hostile environment. | Missing. Spec: a `ci.yml` job (Linux, debug build already produced by the Rust job) runs `zuse serve` on a fresh data dir with a login shell that sleeps 2 s and two copies of fake `claude` and `codex` on PATH, the #782 reproduction. Assert that the IPC socket accepts a connection within 1000 ms (`scripts/benchmark-native.py --mode headless` already measures `ipc_ready_ms`), and that no `slow startup phase` warning appears in the log. Bug caught: any synchronous probe, shell or network call added to assembly (#782 was 4145 ms). | MISSING |
| START-5 | Desktop window open to ready to type stays at or under the last measured baseline (0.60 s warm, `desktop-benchmark.md`) plus a margin. | Missing. Spec: a release-time job on the maintainer's Mac runner that launches the packaged app with a seeded profile five times and reads the `engine attached ms=` log line plus first frame. Fail if the median exceeds 1.0 s. Bug caught: any regression of the #782 or #931 kind on macOS. | MISSING |
| START-6 | Idle desktop with 20 chats does not re-render continuously. | Missing. #188 added `chat_seen_covers_a_message_dated_in_the_future` (crates/doc) and `marking_a_future_dated_chat_seen_settles_after_one_notify` (crates/ui/src/state.rs). Both were removed in #592 (`6d0224671`, 2026-12-07), which carried the December test deletion (#646), and neither exists on `main` now. Spec: restore the `zuse-ui` test. Use a chat whose `last_message_at` is ahead of the clock, mark it seen with the window active, and assert that app state settles after one notify. Bug caught: the 29% idle CPU loop. | MISSING |
| START-7 | Runtime and CLI updates never sit between Send and the turn starting. | `crates/cloud-runtime/src/harness_updates/tests.rs`, `wake_reconfirms_staged_codex_and_continues_image_session_at_idle_boundary`, plus the #871 swap-ordering tests. Covered in depth by updates.md. | TESTED |
| START-8 | The setup checklist keeps its drawn tasks while signals reload after launch. | `crates/ui/src/shell/setup_checklist.rs`, `a_refresh_keeps_drawn_tasks_while_their_signals_reload` | TESTED |
| START-9 | Cloud Send to agent accepting its first prompt has p95 under 5 s (fresh) and under 2 s (resume). | Missing. Last measured as failing (`cloud-prepared-startup-verification.md`, 2026-11-02). Spec: a staging job that sends 10 fresh and 10 resume messages through the real desktop (desktop release gate, flow 2) and records Send to first token. Fail on p95 over budget. Needs the ongoing investigation to set current numbers first. | MISSING |
| START-10 | The hosted web app draws its chat list and the open chat from what it already has: a reload does not wait for the cloud, a sleeping computer's chat shows its messages and takes one, and a recent chat returns at once. Signing out leaves none of it in the browser. | `apps/web-solid/e2e/hosted-chats.mjs` (web workflow), `apps/web-solid/src/core/saved-start.test.ts` | ADDED |
| START-11 | On the web, an open cloud chat lists its models from the server, never from its computer: they are there while it sleeps, a pick goes with the next message, and a list that did not come says so with Retry. | `apps/web-solid/e2e/hosted-chats.mjs` step "a sleeping computer's chat lists its models, and the next message runs with the one picked" (web workflow). |

## Before you touch startup, engine assembly, or the cloud send path, read this

- [ ] Do not add any `await`, subprocess, shell, filesystem walk or network call to `EngineCore::assemble`, `assemble_runtime`, `NativeRuntimeHost::new` or desktop bootstrap. Spawn it, and let the UI show a Checking state.
- [ ] Wrap any new step on those paths in a `BootPhases::mark` so it appears in the `engine boot phases` line. Check that your change produces no `slow startup phase` warning.
- [ ] Measure before and after. `python3 scripts/benchmark-native.py --binary target/release/zuse --mode headless --warmup 45` (and `--mode desktop` on a graphical session). Put both numbers in the PR. A large perf PR without them is not proven.
- [ ] Test with the slow inputs: a login shell that sleeps, duplicate CLI installs, no network, a sleeping cloud computer.
- [ ] On the cloud send path, never add a gate that waits for an update, a catalog or a probe before admitting the message. Admit it, show progress, and start the turn when ready (#871, #953).
- [ ] Do not hide or redraw already-drawn UI while a reload is in flight (#1014). Hold the last state.
- [ ] Check the ongoing startup investigation's findings before changing startup ordering.
- [ ] A faster benchmark is not verification. Open the real app and send a real message (verification-gaps.md).

## Related

- [updates.md](updates.md): updates on the message path.
- [base-runtime-rollouts.md](base-runtime-rollouts.md): cold launch after a base or runtime change.
- [reconnect.md](reconnect.md)
- [verification-gaps.md](verification-gaps.md)
- [machine-cost.md](machine-cost.md): warm pools and speculative wakes are ruled out for cost reasons.
- [cloud-intern-parity.md](cloud-intern-parity.md)

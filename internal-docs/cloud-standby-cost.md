# Why production Boxd machines sit in standby instead of hibernating

Context: the 2026-12-07 production usage export showed ~325 machine-hours of
Boxd standby. Production runs `ZUSE_CLOUD_BOXD_SLEEP_MODE=hibernate` and
`ZUSE_CLOUD_PROVIDER_RECONCILIATION=sleep`. Line numbers are against
`c263b22d` (origin/main).

## Boxd states and calls

| Call | Boxd RPC | Resulting state | `MachineState` |
|---|---|---|---|
| `Boxd::suspend` (providers/boxd.rs:754) | `SuspendVm` | `suspended`: memory stays resident and is billed | `Standby` (boxd.rs:905) |
| `Boxd::hibernate` (boxd.rs:757) | `HibernateVm` | `hibernated`: memory saved to disk | `Paused` |
| `Boxd::set_auto_hibernate` (boxd.rs:806) | `SetAutoHibernateTimeout` | none, because it has no production caller | |

- Every create sets `auto_suspend_timeout_secs: Some(0)` (boxd.rs:724), so Boxd never suspends a machine on its own.
- `Provider::sleep` (boxd_contract.rs:63) always hibernates.
- `Provider::sleep_memory` (boxd_contract.rs:74) suspends only when `SleepMode::Standby` is set.
- Hibernate became the default in #547 (`4003cbca`, 2026-12-03). That change is in production server `e3590d60`.

## Every sleep path, with mode=hibernate

All of these end in `provider.sleep` or `provider.sleep_memory`, and with mode=hibernate both send `HibernateVm`:

- **Lifecycle pause worker** (runtime/lifecycle/worker.rs:487-491): calls `memory_sleep_receipt` for a memory-parked runtime, otherwise `sleep_receipt`. Idle sleep (lifecycle/idle.rs), the max-quiet backstop (lifecycle/backstop.rs `force_sleep_tx`), an overdue start (allocation/rejection.rs), settle-to-sleep after a failed resume (lifecycle.rs) or a stale operation (lifecycle/stale.rs), handoff completion (handoff.rs:344 `lifecycle_action(Pause)`), automation cancel, and recreation and repair quiesce all go through this worker.
- **Direct `provider.sleep`**: recovery (`pause_receipt`), a failed recreation wake (`sleep_confirmed`), certification, and reconciliation `Planned::Sleep` (provider_reconciliation.rs:894).
- `keep_running.rs` only renews running limits, and Boxd has `running_limit: false`. It never sleeps anything.

None of these paths can create a standby machine today. Standby only happens if `ZUSE_CLOUD_BOXD_SLEEP_MODE=standby` is set or a worker runs a binary older than #547.

## Why standby machines stay in standby (the bug class)

1. **Nothing ever moves standby to hibernated.** No deadline, sweep or reconciliation rule sends `HibernateVm` to a `suspended` machine. Every computer memory-slept before the #547 deploy, and never woken since, is still billed for RAM. The export period includes those days. #547's own message says "nothing ever moved it on to hibernation".
2. **Every check treats standby as "already asleep":**
   - The pause worker's `already` check (lifecycle/worker.rs:419-424).
   - `memory_operation` (boxd_contract.rs:94-96).
   - `contract::observed` (providers/contract.rs:219).
   - `sleep_confirmed` (lifecycle.rs) and restore admission.

   So a second pause of a standby machine is a no-op and never hibernates it. In hibernate mode this is now fixed; see Fixes 3.
3. **Reconciliation ignores standby:**
   - `awake()` is `Running` only (provider_reconciliation.rs:302), and `asleep()` includes `Standby` (:305).
   - A standby machine with a live workspace returns `Expected/"not-awake"/Nothing` at :340, so it gets no alert and no observation row.
   - A standby leftover (`replaced`, `builder-leftover`) gets `Nothing` at :407. A standby machine whose workspace was deleted gets `Delete`, but `sleep` mode never deletes, so it stays in standby indefinitely. It does at least record the `workspace-deleted` alert.
   - `quiet_awake_ms` (:447) and the foreign-awake alert only look at `Running`.
4. **A possible but unproven gap.** If `HibernateVm` passes through `suspended` and then fails, the machine stays in standby. `memory_operation` still reports it Completed, so the database records it asleep and the pause is never retried.

## Meter vs provider drift

- **The meter bills running time only.** Settlement bills `cost.running_seconds` (billing/settlement.rs:239). A standby machine costs us money but bills the user nothing.
- **Standby seconds are dropped.** Boxd reports them (`UsageSeconds.standby` and `.hibernated`, providers/boxd_wire.rs:189-191), but `usage()` keeps only `running` (boxd.rs:1019). `MachineUsage` (providers/mod.rs:66) has no field for standby. Now carried; see Fixes 2.
- **The full cost, standby RAM included, is never checked.** It goes to the ledger as `provider-cost`, and nothing compares it with `machine-time`.
- **The daily check misses standby.** The cost check (runtime/provider_reconciliation/cost.rs `evaluate`) has `AwakeAllDay` and `AwakeWithoutActivity`, which use running seconds only, and a per-account cost `Spike` (3x the trailing average and at least $5). A steady standby bill never spikes.
- **No daily provider-vs-meter drift alert exists.** Now built; see Fixes 2.
- **Running while our meter thinks the machine is asleep:**
  - A `Running` machine whose computer the database records asleep is caught by reconciliation (`asleep-in-database`, confirmed after 10 min). Each daily report bills its running seconds.
  - Standby is the case nobody catches.

## Fixes

1. **Implemented, flag OFF by default:** `ZUSE_CLOUD_PROVIDER_RECONCILIATION_HIBERNATE_STANDBY=true`.
   - **What it hibernates:** a `Standby` machine whose workspace is `paused`/`archived` (desired the same), with lifecycle phase `paused`/`ready` and no in-flight operation, is classified `should-sleep/standby-asleep-in-database` and planned `Sleep`.
   - **Leftovers:** standby leftovers (deleted workspace, replaced, builder) are planned `Sleep`. A deleted workspace's machine becomes deletable once hibernated, under the same verdict.
   - **How it acts:** it uses the existing confirmation window (`..._CONFIRM_MS`, 10 min by default), the fresh re-classify plus inspect before acting, operator alerts, and `provider.sleep`, which sends `HibernateVm`. It acts only in `sleep`/`sleep-and-delete` mode; in dry-run it only records alerts.
   - **Memory:** hibernation keeps memory, so memory-parked runtimes wake intact (`activate` sends `WakeVm` for `Paused`).
   - **Unverified:** Boxd accepting `HibernateVm` on a `suspended` VM. Enable on staging first. A failure is logged, alerted and retried each pass. If Boxd refuses, the adapter's `sleep` should `ResumeVm` and then `HibernateVm` for a `Standby` machine.
2. **Built: daily standby and meter-drift alerts** (alerts only, never an action). The daily cost check (`runtime/provider_reconciliation/cost.rs`) now:
   - **Carries standby time.** Boxd's `UsageSeconds.standby` goes through `Usage.standby_seconds` → `MachineUsage.standby_seconds` (0 for adapters without standby) → `cost::MachineDay`.
   - **Flags standby.** An owned machine with at least `ZUSE_CLOUD_COST_ALERT_STANDBY_MS` (default 1 h, range 1 min to 24 h) of standby in the report day raises `cost:standby` (subject `boxd:<machine>:<day>`).
   - **Flags provider-vs-meter drift.** Our meter is Boxd billing settlement: each settled `api_cloud_billing_usage` segment, its machine from the settlement window event (`api_provider_usage_events.provider_resource_id`), and the awake time on its `machine-time` ledger row. The meter counts awake time before any operator credit (`metadata.correction.originalAwakeMs`), because a credit is our own decision and not a gap in the meter. For each owned machine it compares Boxd's running seconds with that metered time:
     - A gap above `ZUSE_CLOUD_COST_ALERT_DRIFT_MS` (default 30 min) raises `cost:meter-drift`. A machine that ran but was never metered counts as 0 metered seconds, and so does a machine we metered that Boxd says never ran.
     - A gap in the day's total over all compared machines above `ZUSE_CLOUD_COST_ALERT_DRIFT_TOTAL_MS` (default 2 h) raises `cost:meter-drift-total`.
     - A machine settled on original terms (provider cost only, no `machine-time` row) can't be compared, so it is skipped.
   - **Which day drift checks.** It compares the day *before* the report day, because settlement keeps retrying a closed day for a while. It runs only when settlement is configured (`BOXD_BILLING_ENABLED`, `BOXD_BILLING_CUTOVER_AT`, `BOXD_ADAPTER_ENABLED`, the same parsing as settlement) and for days on or after the cutover.
3. **Built: in hibernate mode, standby no longer counts as a finished sleep.**
   - **The seam.** `Provider::completes_sleep(state, memory)` lets the adapter answer "does this state finish the sleep I submit?". The default is any asleep state (Standby, Paused, Stopped), so other providers behave exactly as before. `RetainedProvider::completes_sleep` (delegated by `RuntimeProvider`) exposes the same answer to the lifecycle.
   - **Boxd.** Standby finishes a sleep only in `SleepMode::Standby`. In hibernate mode every sleep sends `HibernateVm`, so standby is a sleep that stopped short.
   - **Who asks:**
     - The pause worker's `already` check: a standby machine gets a fresh hibernate instead of a no-op.
     - Boxd `operation`, through `contract::observed_by`: a sleep receipt stays `Pending`.
     - Boxd `memory_operation`: Standby is `Pending` in hibernate mode and `Completed` in standby mode. Hibernated stays `Completed` and stopped stays `Superseded` in both modes.
     - The default `RetainedProvider::receipt_state`, through `contract::inspected_by`.
     - `sleep_confirmed` in the lifecycle.
   - **Not changed:**
     - Wake and restore admission, and the recovery stages' own `sleeping` gate. Standby still counts as asleep for a wake, and a recovery pause receipt goes through Boxd `operation`, so it inherits the new rule.
     - Provider reconciliation, which has its own standby rule in fix 1.
   - **Known edge.** An accepted sleep effect whose machine stays in standby is not submitted again by the same operation ("observed by original identity, never replayed"). It stays pending until its job gives up, and then the settle-to-sleep paths pause again, which now hibernates. This matters only when the mode is flipped from standby to hibernate while a memory sleep is still in flight.
   - **Invariant tests.** `providers::boxd_tests::in_hibernate_mode_no_sleep_completes_in_standby` checks every completion check, both modes and every state, through the adapter and the runtime wrapper. `runtime::lifecycle::worker::tests::a_pause_never_settles_on_standby_when_standby_does_not_finish_the_sleep` checks that the pause worker settles only after a fresh hibernate.
4. **One-off:** after enabling (1) on production, check that the standby hours in the next daily export drop to near zero.

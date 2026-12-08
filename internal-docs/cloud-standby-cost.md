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

   So a second pause of a standby machine is a no-op and never hibernates it.
3. **Reconciliation ignores standby:**
   - `awake()` is `Running` only (provider_reconciliation.rs:302), and `asleep()` includes `Standby` (:305).
   - A standby machine with a live workspace returns `Expected/"not-awake"/Nothing` at :340, so it gets no alert and no observation row.
   - A standby leftover (`replaced`, `builder-leftover`) gets `Nothing` at :407. A standby machine whose workspace was deleted gets `Delete`, but `sleep` mode never deletes, so it stays in standby indefinitely. It does at least record the `workspace-deleted` alert.
   - `quiet_awake_ms` (:447) and the foreign-awake alert only look at `Running`.
4. **A possible but unproven gap.** If `HibernateVm` passes through `suspended` and then fails, the machine stays in standby. `memory_operation` still reports it Completed, so the database records it asleep and the pause is never retried.

## Meter vs provider drift

- **The meter bills running time only.** Settlement bills `cost.running_seconds` (billing/settlement.rs:239). A standby machine costs us money but bills the user nothing.
- **Standby seconds are dropped.** Boxd reports them (`UsageSeconds.standby` and `.hibernated`, providers/boxd_wire.rs:189-191), but `usage()` keeps only `running` (boxd.rs:1019). `MachineUsage` (providers/mod.rs:66) has no field for standby.
- **The full cost, standby RAM included, is never checked.** It goes to the ledger as `provider-cost`, and nothing compares it with `machine-time`.
- **The daily check misses standby.** The cost check (runtime/provider_reconciliation/cost.rs `evaluate`) has `AwakeAllDay` and `AwakeWithoutActivity`, which use running seconds only, and a per-account cost `Spike` (3x the trailing average and at least $5). A steady standby bill never spikes.
- **No daily provider-vs-meter drift alert exists.**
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
2. **Proposed: a daily standby alert.**
   - Carry `standby_seconds` through `Usage` → `MachineUsage` → `cost::MachineDay`.
   - Add a `StandbyWithoutActivity` finding (standby above `awake_alert_ms` for an owned machine), and a per-day drift finding when provider `cost_micros` exceeds what metered running seconds explain by more than a floor.
3. **Proposed: make standby not count as done for a pause in hibernate mode.**
   - In `memory_operation`, `Standby` should report `Pending` when the mode is `Hibernate`, so a hibernate that stopped at `suspended` is retried.
   - The pause worker's `already` check should not count `Standby` for Boxd in hibernate mode. Pair this with an invariant test that no sleep path in hibernate mode can finish with a `Standby` machine.
4. **One-off:** after enabling (1) on production, check that the standby hours in the next daily export drop to near zero.

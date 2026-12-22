# One controller per cloud computer

Status: design, no implementation. Tracks ZUSE-306 (track B). Code references are to main `d6f30a138` (0.29.3), read on 2026-12-22. Nothing here was compiled, run or measured; numbers marked "about" are estimates from file sizes.

Paths are shortened: `rt/` is `crates/cloud/src/runtime/`, `guest/` is `crates/cloud-runtime/src/`, `infra/` is `infra/cloud/`.

## Summary

A cloud computer has about 25 small state machines, and no single place that knows what the computer should be doing. Each one is reasonable alone. The incidents come from the gaps between them: a resume that was only slow was treated as a broken binary, a computer slept while it was swapping its runtime, a first start needed two updates.

This design replaces them with:

- **one record per computer**: what we want (desired), what we last saw (observed), the one step in progress, and the last failure with a typed cause;
- **one pure function**, `step(desired, observed, now)`, that chooses at most one next step;
- **one leased reconciler** that runs that step and is the only writer of lifecycle state;
- **one policy table** from failure cause to action;
- **a supervisor that reports and executes**, and never interprets a failure.

```
 message / Pause / Archive / Delete / release promoted / idle time reached
        │ intents (short write in the caller's transaction)
        ▼
 ┌───────────────── computer record (one row) ─────────────────┐
 │ desired │ observed │ step in progress │ last failure (cause) │
 └────┬───────────────────────▲────────────────────────────────┘
      │ claim (lease + epoch) │ facts
      ▼                       │
 step(desired, observed, now) ─▶ at most one Step + next check time
      │
      ├─▶ provider adapter    create, wake, sleep, delete, inspect
      ├─▶ supervisor          start, stop, swap (with a standing order), restore
      └─▶ child job           capture, restore from archive, repair
```

Terms used throughout: a **module** has an **interface** and an **implementation**; a module is **deep** when a small interface hides a lot. A **seam** is where the interface sits, an **adapter** is one implementation behind it. **Leverage** is what callers gain; **locality** is that a change or a bug stays in one place.

---

## 1. Current state

### 1.1 Where state lives

There are four kinds of store, and most facts are in more than one:

1. **Columns** on `api_cloud_workspaces`: `state`, `desired_state`, `runtime_state`, `status_code`, `next_action_at`, `provider_sandbox_id`.
2. **`request_config` JSON** on the same row: `rustLifecycleOperation`, `rustWakeAfterPause`, `rustRecreation`, `rustStorageEnrollment`, `runtimeRelease`, `rustVerifiedRuntimeGate`, `rustRuntimeGate*`, `rustLastLaunchFailure`, `runtimeBootstrapReceipt`, and more.
3. **Operation tables**, one per kind, each with its own `phase`.
4. **The computer and process memory**: update journals, probation markers, supervisor receipts, and maps in the server worker.

`rt/lifecycle.rs:258` (`phase`) shows the cost: every phase change is written to the operation row and copied into `request_config`. 26 non-test Rust and SQL files read or write `rustLifecycleOperation`. `desired_state='paused'` is written from at least eight places: `rt/lifecycle.rs:905`, `:1043`, `:1061`, `rt/repair.rs:244`, `rt/lifecycle/idle.rs:250`, `rt/lifecycle/backstop.rs:261`, `rt/lifecycle/reconciliation_pause.rs:80`, `rt/recreation/worker.rs:158`. Lifecycle operation rows are inserted from 11 files.

### 1.2 Inventory

| # | State machine | Store | Written by | Reference |
|---|---|---|---|---|
| 1 | Workspace state | columns | almost every row below | `rt/lifecycle.rs:519-531` (transition table) |
| 2 | Lifecycle operation: quiescing, quiesced, pausing, paused, waking, launching, ready | `zuse_rust_lifecycle_operations` and a JSON copy | 11 files | `rt/lifecycle.rs:248-278`, migration 0005 |
| 3 | Provider effect: submitting, accepted, rejected, uncertain | `provider_effects` on the operation | lifecycle worker; recovery has its own version | `rt/lifecycle/worker.rs:180-300`, `rt/recovery/stages.rs` |
| 4 | Wake after pause | `request_config.rustWakeAfterPause` | message admission, lifecycle worker | `rt/lifecycle/task_wake.rs:78-92` |
| 5 | Jobs: pending, running, completed, failed | `zuse_rust_jobs` | job runner, backstop | `jobs.rs`, migration 0001 |
| 6 | Allocation: planned, creating, allocated, launching, ready | `zuse_rust_allocations` | allocation worker | `rt/allocation.rs`, migration 0004 |
| 7 | First start inside the guest | `rustGuestStart` in the job, guest status file | allocation worker, `managed-base-fresh-start.py` | `rt/allocation/guest_start.rs:36-45` |
| 8 | Storage enrollment: prepared, committed | `rustStorageEnrollment` | bootstrap | `rt/startup_binding.rs:2-46` |
| 9 | Repair: quiescing, stopping, stopped, starting, waiting-for-runtime, attention-required, ready, failed | `zuse_rust_runtime_repairs`, supervisor `repairs` | repair worker | `rt/repair/worker.rs:335`, migration 0021 |
| 10 | Recreation: waking, quiescing, capturing, retiring, restoring, waiting-for-runtime, ready, attention-required, cancelled | `zuse_rust_computer_recreations` and a JSON copy | recreation worker | `rt/recreation/worker.rs:50-316`, migration 0027 |
| 11 | Recovery (archive capture) | `zuse_rust_recovery_operations` | recovery worker | `rt/recovery.rs`, migration 0006 |
| 12 | Restore: planned, allocated, restoring, restored, launching, ready | `zuse_rust_restores` | restore worker | `rt/restore.rs:383-553`, migration 0007 |
| 13 | Deletion and archive retirement | `zuse_rust_deletions`, `rustDeleteOperation` | deletion worker | `rt/deletion.rs:249-396`, migration 0008 |
| 14 | Memory recovery | `rustMemoryTransportRecovery` | guest report | `rt/lifecycle/memory_recovery.rs` |
| 15 | Runtime offer: pending, downloading, committed, rolled-back, failed | `zuse_rust_runtime_updates` | update poll, attestation, expiry, demand | `rt/runtime_updates.rs:533-866`, `:967` |
| 16 | Attempt ledger | `zuse_rust_update_attempts` by trigger | triggers | `rt/update_attempts.rs`, migration 0100 |
| 17 | Runtime pin | `request_config.runtimeRelease` | attestation, launch rollback | `rt/runtime_updates.rs:448-513`, `:621-861` |
| 18 | Launcher gate | `rustVerifiedRuntimeGate`, `rustRuntimeGate*` | 60 s sweep, runtime report | `rt/runtime_updates/launcher.rs:75-150` |
| 19 | Swap lease (5 s) | `zuse_rust_update_swaps` | API route, mailbox poll | `rt/update_attempts.rs:122-190`, `rt/mailbox.rs:518-560` |
| 20 | Agent CLI update | harness tables | runtime poll | `rt/harness_updates.rs` |
| 21 | Launch rollback record | **worker memory** | launch path | `rt/launch_repair.rs:79-104` |
| 22 | Launch report | **worker memory**, then `rustLastLaunchFailure` | launch path | `rt/launch_report.rs:36-75` |
| 23 | Root update journal: staged, swapped, committed | root-owned file | `runtime-update.py` | `:391` (recovery), `:674` (rollback) |
| 24 | Owned update journal | file beside the binary | runtime | `guest/updates/swap.rs:168-260` |
| 25 | Probation, healthy and rollback markers | files in the data directory | runtime, supervisor, helper | `guest/updates/swap.rs:507-615` |
| 26 | Supervisor: receipts, relaunches, rollbacks, repairs, recoveries | files and memory | supervisor | `infra/runtime-supervisor.py:227-564` |
| 27 | Memory park | runtime memory and `wake.sock` | runtime | `guest/lifecycle.rs`, `guest/parking.rs` |
| 28 | Mailbox command and execution | mailbox tables | mailbox, admission | `rt/mailbox.rs` |

Rows 20 and 28 stay outside this design except for one fact each: "a swap would interrupt work" and "work is waiting".

### 1.3 How they coordinate today

- **Job leases** (120 s, `rt/lifecycle.rs:867`) fence database writes, not effects. A worker whose lease ended can still finish a provider call. `rt/lifecycle/backstop.rs:254-256` relies on this: the old worker "is fenced by the new current operation" at its *next database write*.
- **A process-local file lock**, `effects::Guard` (`rt/effects.rs:175`), prevents two effects for one computer on one host.
- **`runtimeGeneration`** fences credentials when a computer is replaced. This works well and stays.
- **Effect receipts** record the intent before the provider call and look at the machine before calling again. This is the best mechanism in the area. The recovery version (`rt/recovery/stages.rs`: settle 90 s, prove "did not happen", resubmit, give up at 10 min) is stronger than the lifecycle one. The design keeps it, once.
- **The swap lease** stops the mailbox from leasing commands during a swap. No sleep path looks at it: `eligible` and `BUSY` in `rt/lifecycle/idle.rs:5` and `:52` do not, nor do `reconciliation_pause.rs` or the backstop.
- **The launcher sweep** runs a 20 s inspect-and-execute with no lease; it checks only that the machine is still running (`rt/runtime_updates/launcher.rs:95-120`). It can overlap a pause.
- **Five separate meanings of "busy"**: `idle.rs:52` (`BUSY`), `awake.sql`, `keep_running.rs:24` (`BUSY_COMPUTERS`), `provider_reconciliation/facts.sql` and `update_attempts.rs:12` (`SWAP_BUSY_SQL`). COST-02 exists because they drifted.

### 1.4 Clocks

| Clock | Value | Where |
|---|---|---|
| Launch re-delivery | 2 s | `rt/lifecycle/worker.rs:167` |
| Swap lease | 5 s | `crates/protocol/src/cloud_runtime_updates.rs` |
| Launcher sweep; stale lifecycle sweep; update expiry sweep | 60 s each | `apps/cloud/src/main.rs:1401-1413`, `rt/lifecycle/stale.rs:21`, `rt/runtime_updates.rs:39` |
| Allocation relaunch | 60 s | `rt/allocation.rs:185` |
| Guest first start fallback, then settled | 75 s, 135 s | `rt/allocation/guest_start.rs:36-40` |
| Effect settle, then give up | 90 s, 10 min | `rt/recovery/stages.rs:8-10` |
| Quiesce unanswered | 120 s | `rt/lifecycle/worker.rs:22` |
| Repair readiness; lost runtime; unresolved create; CLI offer unacknowledged | 3 min each | `rt/repair/worker.rs:87`, `rt/lifecycle/backstop.rs:35`, `rt/effects.rs:253`, `rt/runtime_updates.rs:36` |
| Idle re-check cap | 5 min | `rt/lifecycle/idle.rs:57` |
| Start, resume and stale operation; failed setup | 10 min each | `rt/effects.rs:256`, `rt/lifecycle.rs:1121`, `rt/lifecycle/stale.rs:24`, `rt/lifecycle/backstop.rs:53` |
| Running limit renewal | 10 min | `rt/keep_running.rs:12` |
| Update attempt; restore launch | 30 min each | `rt/runtime_updates.rs:27`, `rt/restore.rs:29` |
| Runtime's background download gate | 30 min | `guest/updates/agent.rs:35` |
| Backstop | 1 h | `rt/lifecycle/backstop.rs:28` |
| Provider reconciliation | 20 min default, 5 min retry | `rt/provider_reconciliation.rs` |

Two of these collide. The server marks an attempt `downloading` when it makes the offer (`rt/runtime_updates.rs:589`), before any bytes move, and gives it 30 minutes. The runtime may wait 30 minutes for a quiet moment before it starts the download.

### 1.5 Where the ZUSE-306 map was wrong or incomplete

1. **Six places can restore the previous runtime, not three:**
   - the server, `rt/launch_repair.rs:182`;
   - the supervisor watchdog, `infra/runtime-supervisor.py:396`;
   - the runtime's second unproven start, `guest/updates/swap.rs:397` (owned) and `:543` (root);
   - the runtime when `run()` returns **any** error before health, `apps/cloud-runtime/src/main.rs:234-243`;
   - the runtime when the exec itself fails, `guest/updates/swap.rs:352`;
   - the root helper after an interrupted swap, `infra/runtime-update.py:391`.
2. **The update id mismatch is server against guest, not Python against Rust.** The server accepts up to 128 characters of `[A-Za-z0-9_-]` (`rt/runtime_updates.rs:641`). The runtime and both Python programs accept up to 160 and also `.` and `:`. The runtime alone refuses `.` and `..`.
3. **#1229 stopped the wrong rollback but not the wrong diagnosis.** A guest refusal is still returned as `ProviderError::Unavailable` (`rt/launch_repair.rs:167-177`), and `rt/lifecycle.rs:150` then turns every provider error into `cloud_retained_provider_failed`.
4. **The watchdog ignores exit 0.** Every other exit code and every signal during probation, including an out-of-memory kill, restores the previous runtime.
5. **The base's compatibility value is read and then discarded.** `rt/runtime_updates.rs:345` selects it; `:393` passes `map(|_| None)`. This came in with #871 together with the launcher check, and `cloud-runtime-updates.md` still describes the older rule. Nothing in the repo writes the field into a base manifest, so restoring line 393 alone changes nothing.
6. **Health depends on the network.** `startup_healthy()` runs only after enrollment, storage commit and engine adoption (`apps/cloud-runtime/src/main.rs:1729`). An API outage during probation therefore looks like a bad binary, and item 1's fourth decider acts on it.
7. **The server's rollback record can be lost.** It lives in a `Mutex` in the worker until the pin is written (`rt/launch_repair.rs:79-104`). If the worker stops in between, the computer runs one version and the server believes another.
8. **Home-directory layouts never pass the launcher check.** `launcher::receipt` returns `None` for them, so they are always judged strict and end as "needs recreation".
9. **A demand update takes a second pool connection inside a transaction.** `demand_runtime_update` (`rt/runtime_updates.rs:967`) runs inside the admission transaction and calls `mark_update_now`, which begins another on the same pool. It is bounded to 2 s, but it is the pattern DB-6 forbids.

---

## 2. Target model

### 2.1 Module and seam

The module is `crates/cloud/src/computer/` with this public interface:

```rust
/// Writes an intent in the caller's transaction. Never does I/O.
pub async fn intend(tx: &mut PgTransaction<'_>, computer: &ComputerId, intent: Intent, now: Millis)
    -> Result<Accepted, ApiError>;
/// Records something that was seen. Never chooses an action.
pub async fn observe(tx: &mut PgTransaction<'_>, computer: &ComputerId, fact: Fact, now: Millis)
    -> Result<(), ApiError>;
/// Read model for routes, lists and support.
pub async fn view(conn: &mut PgConnection, computer: &ComputerId) -> Result<ComputerView, ApiError>;
/// Worker entry: claims one due computer and advances it by at most one step.
pub async fn reconcile_once(&self, now: Millis) -> Result<Option<Advanced>, ApiError>;
```

Everything else is private: the record, the step function, the policy and deadline tables, leases and effects. The deletion test passes: without this module, its logic returns to the 11 files that insert operations today.

Two seams have more than one adapter and are therefore real:

- `Provider` (`providers/contract.rs`), unchanged. Quirks such as `completes_sleep`, `runtime_ready` and `memory_sleep` stay behind it.
- `Guest`, new: `facts`, `start`, `stop`, `swap`, `restore`. Its adapters are `ControlGuest` (new supervisors), `LegacyGuest` (today's launcher, helper and repair commands), and an in-memory guest for tests.

### 2.2 The record

New table, migration `0115_computers.sql` (next free number; it must also go in the `infra/cloud/database.py` manifest, UPD-13):

```sql
CREATE TABLE zuse_rust_computers (
  workspace_id        text PRIMARY KEY,
  generation          bigint NOT NULL,
  mode                text   NOT NULL DEFAULT 'legacy',  -- legacy | shadow | controller
  -- desired
  desired_presence    text   NOT NULL,   -- awake | asleep | archived | deleted
  desired_reason      text   NOT NULL,   -- message | user | idle | credit | quiet-limit | recreate | ...
  desired_revision    bigint NOT NULL DEFAULT 1,
  desired_base        text,              -- managed release id; differs from observed during an update
  update_urgency      text   NOT NULL DEFAULT 'background',
  awake_until         bigint,            -- when idle asks for sleep; NULL while work holds it
  -- observed, only what is queried
  machine_id          text,
  machine_state       text   NOT NULL DEFAULT 'unknown',
  machine_seen_at     bigint,
  runtime_state       text   NOT NULL DEFAULT 'unknown',
  runtime_seen_at     bigint,
  running_sha256      text,
  proven_sha256       text,              -- last version that passed its health proof here
  observed            jsonb  NOT NULL DEFAULT '{}',
  -- the one step in progress
  step                jsonb,             -- {id, kind, args, startedAt, deadlineAt, effect}
  -- last failure
  failure_cause       text,
  failure_count       integer NOT NULL DEFAULT 0,
  failure             jsonb,             -- {stepId, code, detail, exitCode, signal, at}
  -- scheduling and fencing
  epoch               bigint NOT NULL DEFAULT 0,
  lease_token         text,
  lease_expires_at    bigint,
  due_at              bigint NOT NULL,
  updated_at          bigint NOT NULL,
  CHECK (desired_presence IN ('awake','asleep','archived','deleted')),
  CHECK (mode IN ('legacy','shadow','controller')),
  CHECK (step IS NULL OR step ? 'deadlineAt')
);
CREATE INDEX zuse_rust_computers_due ON zuse_rust_computers (due_at) WHERE mode <> 'legacy';
```

A second table, `zuse_rust_computer_steps`, appends one row per finished step: cause, times and epoch, kept 30 days. It answers "why did this computer do that" and never drives anything. Both tables need the grants pattern from migration 0100. The implementation must also add them to `account_deletion.rs`.

`CHECK (step ? 'deadlineAt')` makes "every in-progress state has a deadline" a database rule instead of a habit.

**Why a new table and not more columns.** Admission locks the workspace row on every message. The reconciler's bookkeeping (lease, observations) should not contend with it. Only a visible change locks both, in the existing order: control owner, workspace, **computer**, operation, job.

**What it reuses or replaces:**

| Existing | Becomes |
|---|---|
| `api_cloud_workspaces.state`, `desired_state`, `runtime_state`, `status_code` | Projection, written by one function in the same transaction. Apps keep reading the same words. |
| `request_config.rustLifecycleOperation` | Projection while old runtimes need the lifecycle directive |
| `zuse_rust_lifecycle_operations` | History for old rows; the directive source for old runtimes until the window ends |
| `zuse_rust_jobs`, lifecycle and repair kinds | Not used. `due_at` and the lease on the record replace them. |
| `zuse_rust_allocations`, `zuse_rust_restores`, `zuse_rust_recovery_operations` | Kept as **child records**: machine name, sealed boot token, manifest. Their `phase` stops driving. |
| `zuse_rust_runtime_repairs`, `zuse_rust_computer_recreations` | No new rows after phase 5 |
| `zuse_rust_runtime_updates` | Kept for the wire offer; its state is derived from the step |
| `zuse_rust_update_swaps` | Kept: the mailbox guard is cheap and correct. Only the module writes it. |
| `zuse_rust_machine_ledger` | Unchanged; the auditor needs independent ownership records |

No applied migration is edited, and nothing is dropped in this redesign.

### 2.3 Desired state

Where the brief says awake, asleep or deleted, the code needs a fourth value. **`archived`** means "capture, verify, then remove the machine and keep the chat" (`rt/recovery.rs`, `rt/deletion.rs:249`). It is not asleep, because its machine must go away. It is not deleted, because its data must stay.

**The runtime target is derived, not stored.** `runtime_resolution` already computes it from channel, account, architecture, base and failures. Storing it would make promoting or retiring a release a fleet-wide write that can go stale. The record stores only what cannot be derived: urgency, and the exact release named by a swap step. Promoting a release sets `due_at` on awake computers, a few at a time.

**Idle is a time, not a sweep.** `awake_until` is computed by one function, `holds(work, now)`:

```rust
pub struct Work {
    pub last_activity: Millis,
    pub turn: Option<WorkingTurn>,        // working only; waiting for a person is not here
    pub background: Option<Background>,   // with last progress time
    pub undelivered: bool,                // admitted messages the runtime has not taken
}
pub fn holds(work: &Work, limits: &Limits, now: Millis) -> Hold; // Until(time, reason) or None
```

The five busy predicates in 1.3 all become callers of `holds`. A turn waiting for an answer has no field to be counted in, so COST-02 cannot drift again. Each hold has a maximum, which closes COST-15 and COST-16.

### 2.4 The step function

```rust
/// Pure: no clock, no database, no randomness.
pub fn step(desired: &Desired, observed: &Observed, now: Millis) -> Decision;

pub struct Decision {
    pub step: Option<Step>,    // at most one
    pub check_at: Millis,      // always set: when to look again if nothing happens
    pub because: Because,      // typed, logged, compared in shadow mode
}

pub struct Observed {
    pub generation: i64,
    pub machine: Seen<Machine>,            // Absent, Creating, Running, Standby, Asleep, Starting, Unknown
    pub runtime: Seen<Runtime>,            // NotStarted, Starting, Serving, Parked, Exited(Exit), Unreachable
    pub version: Version,                  // base, running, proven, previous, staged
    pub guest: GuestAbility,               // from capabilities, supervisor ping and base manifest
    pub storage: Storage,                  // NotEnrolled, Enrolled, Captured(ArchiveId)
    pub target: Option<RuntimeTarget>,     // resolved by the caller
    pub swap_safe: SwapSafety,             // Safe, Busy(why), Unknown
    pub in_progress: Option<InProgress>,   // step, started, deadline, effect state
    pub failure: Option<Failure>,          // cause, count, at
}
pub struct Seen<T> { pub value: T, pub at: Millis }  // too old for the decision means Unknown

pub enum Step {
    Look(Subject),                     // Machine or Guest: get a fresh fact
    Create { from: Source },           // Base or Archive
    Wake,
    Start { version: Sha256 },         // cold start, or resume of a parked runtime
    Quiesce { full: bool },
    Sleep { memory: bool },
    PrepareLauncher,                   // old bases only
    Swap { to: Sha256, order: StandingOrder },
    Restore { to: Sha256 },            // previous runtime
    Repair,                            // retire leftovers, then start the same version
    Capture,                           // child job: archive and verify
    Remove,                            // delete the machine
    GiveUp { cause: Cause },           // visible stop; the machine is slept first
}
```

Rules are evaluated in this order; the first match wins:

1. **An effect with an unknown outcome:** `Look(Machine)`. Never submit a second change on top of an unknown one.
2. **A step in progress:** wait until its deadline. At the deadline, record its timeout cause and continue below.
3. **Desired deleted:** `Remove`. Needs no guest.
4. **A stale fact that this decision needs:** `Look`.
5. **An unhandled failure:** the policy table (2.5).
6. **Desired archived:** `Quiesce`, `Capture`, `Remove`. If nothing was ever enrolled, `Remove` directly.
7. **Desired asleep:** `Quiesce` if serving, then `Sleep`. Unanswered quiescence still sleeps (COST-11).
8. **Desired base differs:** `Quiesce { full }`, `Sleep`, `Capture`, `Remove`, `Create { Archive }`, `Start`.
9. **Desired awake:** `Create`, `Wake`, `Start`, whichever is missing.
10. **Serving and a better runtime is staged and `swap_safe == Safe`:** `Swap`.
11. **Otherwise:** nothing; `check_at` is the nearest deadline.

Because updates come after rule 9, an update can never stand between a message and its turn (START-7, UPD-01). Because there is one step slot, sleep and swap cannot overlap.

### 2.5 Typed causes and the policy table

`crates/protocol/src/computer_control.rs` defines the wire half (what a guest can report). The server adds provider and authority causes.

| Cause | Evidence | Action | Limit, then |
|---|---|---|---|
| `BinaryCannotStart` | exit 126/127, exec error, launcher refuses the version, hash mismatch | Restore the previous version, if this version is unproven here | 1 per release per computer; 2 per release, then stop offering it |
| `HealthProofFailed` | exited by itself twice, or silent past the proof deadline, before local proof | Same | Same |
| `ResumeUnconfirmed` | supervisor code `runtime_supervisor_resume_unconfirmed` | Look, then deliver the same start again. **Never touch the binary.** | 10 min, then sleep and show |
| `GuestBusy` | repair, recovery or restore in progress in the supervisor | Wait and look | Step deadline |
| `GuestFenced` | supervisor identity mismatch, runtime revoked | Look; if the generation is current, `Repair` | 1, then show |
| `OutOfMemory` | killed, and the service cgroup's `oom_kill` count rose | Start the same version | 3 in 10 min, then sleep and show "ran out of memory" |
| `Killed` | any other signal, or Rust panic exit 101 after proof | Start the same version | 3 in 10 min, then `Repair` once |
| `ProviderUnavailable` | timeout, 5xx, rate limit | Same step, with backoff | Step deadline |
| `ProviderOutcomeUnknown` | the call may have been accepted | Look; resubmit only when proven not done | 90 s settle, 10 min |
| `ProviderRejected` | provider refused the request | Give up | At once |
| `MachineMissing` | not found, confirmed 3 times | From archive if one is verified, else show | At once |
| `NetworkNotReady` | setup or start could not reach a required host | Same step, with backoff. Never a repair. | 10 min, then show Retry |
| `ServerUnreachable` | the runtime runs but cannot reach our API | Nothing on the guest; it retries itself | None. Not evidence about the binary. |
| `CredentialExpired` | authority refuses the stored identity | Issue a new boot grant for this generation, `Start` | 1, then show |
| `StorageNotAttached` | storage missing, or a different incarnation | `Look(Guest)`, then start again | 3, then show. Never a new empty store. |
| `LauncherUnproven` | old base with no verified gate | `PrepareLauncher` | 5, then "needs recreation" |
| `QuiesceUnanswered` | no receipt in 120 s | `Sleep` anyway, unless a capture needs the receipt | At once |
| `Unrecognized` | anything else | Same step again; log the exact code | Step deadline, then show |

Rules that make this safe:

- **Only `BinaryCannotStart` and `HealthProofFailed` lead to `Restore`.** A unit test walks every cause and asserts this (UPD-17).
- **`Unrecognized` never restores.** A new supervisor code read by an old server falls here, so version skew fails towards doing less.
- **Each give-up sleeps the machine first.** No row ends with a machine left running (COST-12).
- **The classifier is one function** from a guest report to a cause, tested with the shared fixtures. `launch_report::classify`, `launch_failure`, `provider_error` and `resume_failure_terminal` go away.

### 2.6 Lease and fencing

**Claim** (short transaction, no I/O):

```sql
UPDATE zuse_rust_computers SET epoch = epoch + 1, lease_token = $1, lease_expires_at = $now + 60000
WHERE workspace_id = (
  SELECT workspace_id FROM zuse_rust_computers
  WHERE mode <> 'legacy' AND due_at <= $now
    AND (lease_expires_at IS NULL OR lease_expires_at <= $now)
  ORDER BY due_at LIMIT 1 FOR UPDATE SKIP LOCKED)
RETURNING *;
```

**Run:** resolve inputs and call `step`; save the step with its request id; commit; do the effect with no connection held; save the outcome `WHERE lease_token = $1 AND epoch = $2`.

How a late worker is stopped:

1. **Before the effect.** An effect starts only if the lease has more time left than the effect's own timeout. Provider and guest calls are capped at 45 s and the lease is 60 s. Longer waits are not held: the step is saved, `due_at` is set, and the lease is released.
2. **At the guest.** Every command carries `{generation, epoch, stepId}`. The supervisor saves the highest epoch it has seen and refuses a lower one. This fence does not exist today.
3. **At the provider.** Providers have no fence we can rely on. The new owner finds an effect marked `submitting`, treats the outcome as unknown (rule 1), and looks before it acts.
4. **At the database.** A result from an old epoch matches no row. It is kept in the step history as late.

**A forced sleep** (today's backstop) is no longer a second writer. It is an intent, `desired_presence = asleep`, plus a step whose deadline has passed.

**Swap grants come from the API process.** The runtime asks `serve` for the swap at the moment it is quiet, and waits only 2.5 s. The route calls the module's `grant_swap`, which runs the same `step` function in one short transaction and answers "yes" only if the answer is `Swap`. So "one reconciler" means one module and one lease, not one process.

### 2.7 Connections and locks

- **Worker:** no new pool and no session locks. Default pool is 3. The controller runs at most 4 computers at once; each holds a connection only for claim, save step and save result. Allocation today already runs 4 at once on this pool.
- **Serve:** an intent adds one `UPDATE` to the admission transaction, on the connection it already holds. `demand_runtime_update` becomes an intent, which removes the second acquire in 1.5 item 9.
- **Steady state:** a healthy awake computer is looked at when its nearest deadline comes, at most every 10 minutes, from database facts only. It makes no provider call, except the running-limit renewal some providers need. 1,000 awake computers cost about 2 claims a second.
- **Hints:** `lifecycle::wakeup` stays as the "look now" hint. A lost hint costs at most the worker's normal due query.

### 2.8 Deadlines

All in `computer/deadlines.rs`, as one table. Product limits keep their present values; the point is one place, not new numbers.

| Name | Value | Replaces |
|---|---|---|
| Effect call | 45 s | assorted exec timeouts |
| Effect settle, give up | 90 s, 10 min | `EFFECT_SETTLE_MS`, `EFFECT_WAIT_LIMIT_MS`, `UNRESOLVED_CREATE_WINDOW_MS` |
| Quiesce | 120 s | `QUIESCE_TIMEOUT_MS` |
| Sleep submitted, then confirmed | 10 min | stale sweep |
| Start until enrolled, first launch | 60 s per try, 10 min in total | `RELAUNCH_AFTER_MS`, `ALLOCATION_START_DEADLINE_MS` |
| Wake until serving | 10 min | `RESUME_FAILURE_DEADLINE_MS`, stale sweep, `READINESS_WINDOW_MS` |
| Create from archive until serving | 30 min | `LAUNCH_DEADLINE_MS` |
| Capture | 3 h | `CAPTURE_LIMIT_MS` |
| Swap: local proof | 60 s | second-start rule, `UPDATE_ROLLBACK_WAIT` |
| Swap: server sees the new version | 10 min, then `Look`, never a restore | `UNCONFIRMED_AFTER` |
| Download without progress | 5 min, counted **from the first byte** | `IN_FLIGHT_DEADLINE_MS` |
| Runtime silent | 3 min, then `Look(Guest)` | `LOST_RUNTIME_GRACE_MS` |
| Idle | account setting | idle sweep |
| Quiet limit | 1 h | `BACKSTOP_GRACE_MS` |
| Working turn, background work | see decision 3; 8 h | none; `MAX_DEFAULT_MS` |

Running-limit renewal becomes part of the `check_at` of a held computer, only where the manifest says `running_limit`.

**One sweep stays on purpose.** Provider reconciliation compares the provider's list with the database. It must stay independent, because it catches bugs in this controller. It loses its own pause path: it writes facts and an intent. A machine we own that is awake with no reason still raises the cost alert, and it may still sleep a machine whose record is broken. It is an auditor, not a second controller.

### 2.9 Intents

| Caller | Intent | Effect |
|---|---|---|
| Message admitted | `NeedAwake { command }` | desired awake, `due_at = now`; same transaction as the message |
| Idle time reached | none | `awake_until` is a deadline the step function reads |
| Pause; no credit; quiet limit | `WantAsleep { reason }` | desired asleep |
| Archive, unarchive | `WantArchived`, `NeedAwake` | |
| Delete | `WantDeleted` | revokes credentials in the same transaction, as today |
| "Update computer" | `WantBase { release }` | desired base |
| A message needs a newer runtime | `WantUpdateNow` | urgency only; the message rule is unchanged |
| User presses Retry | `Retry` | clears the failure count |

`rustWakeAfterPause` disappears. A message during a pause sets desired awake; when the sleep step ends, the next decision is `Wake`. Today a wake that cannot start drops the marker and the message waits for the next send (`rt/lifecycle/task_wake.rs:175`). With a stored desire there is nothing to drop.

Refusals the user must see at once (no capacity, no credit) stay in admission, before the intent is written.

### 2.10 Supervisor protocol

The supervisor keeps its socket and its strict parser. `ping` already advertises versions (`infra/runtime-supervisor.py:203`), so support is announced as `controllerVersion: 1`.

**Facts** (`facts` command; the answer is one JSON object):

```json
{"version":1,"bootNonce":"…","epoch":41,"generation":3,
 "runtime":{"state":"exited","sha256":"…","startedAt":1766400000000,
            "exit":{"code":null,"signal":9,"outOfMemory":true},
            "startsThisBoot":2,"localProofAt":null,"stderrCode":null},
 "swap":{"stepId":"…","to":"…","previous":"…","outcome":"restored","reason":"exited-before-proof"},
 "launcher":{"compatibility":1},
 "lastRefusal":{"code":"runtime_supervisor_resume_unconfirmed","at":1766400000000}}
```

`outOfMemory` comes from comparing the service cgroup's `memory.events` `oom_kill` before and after the child. Agent processes are in their own slice (KILL-9), so their kills are not counted. Where the cgroup is unreadable the field is absent, which means "unknown", never "no".

**Commands:** `start {version}`, `stop {full}`, `swap {to, order}`, `restore {to}`. All carry `{generation, epoch, stepId}`. All are safe to repeat: the same `stepId` returns the recorded outcome. Every refusal is one stable code in the **answer**, not on stderr, so `rt/repair/worker.rs`'s lost error text cannot recur.

**Restarting a killed runtime stays in the supervisor** (KILL-3, 4, 6). This is a standing instruction given with `start`: "if killed, start the same version again, at most 3 times in 10 minutes". It chooses no version and changes no desired state. Moving it to the server would turn a 1-second recovery into a lost-contact timeout.

### 2.11 Health proof

Two proofs, because they answer different questions:

- **Local proof:** this binary runs on this machine. The process started, opened its storage and engine, and opened its local socket. It needs no network. The runtime reports it to the supervisor.
- **Serving proof:** the computer is usable. The server saw this version enroll or attest for this generation.

Only the absence of **local** proof is evidence against a binary. Missing serving proof is `ServerUnreachable`, `CredentialExpired` or similar. `proven_sha256` is set when the server has seen both.

This requires moving the health report in `apps/cloud-runtime/src/main.rs` ahead of enrollment. The engine is adopted after storage commit today, so phase 4 must first confirm that the engine can open its store without the server's answer. If it cannot, local proof ends at "opened the storage journal and answered its capability check", which is weaker but still needs no network.

### 2.12 One contract

- **Types:** `crates/protocol/src/computer_control.rs`, the only definition.
- **Fixtures:** `crates/protocol/fixtures/computer-control/v1/*.json`. Each has the frame, `valid` or the exact refusal code, and for failures the expected `Cause`.
- **Conformance:** a Rust test encodes and decodes every fixture. `infra/cloud/tests/computer-control.py` sends the same files through the real supervisor parser and helper. A new fixture that only one side understands fails CI. The pattern exists: `fixtures/runtime-release-v1.json` is already read by both sides.
- **Ids:** the server issues `[A-Za-z0-9_-]{1,128}`. Guests accept what they accept today, so old ids stay valid.
- **Skew:** facts tolerate unknown fields. Commands stay strict, and new ones are sent only where advertised. An unknown cause reads as `Unrecognized`.

### 2.13 Bases and the "launcher confirmed" hop

- A base's manifest states `rustComputerControllerVersion: 1` and `rustHarnessRuntimeCompatibilityVersion: 1`. Certification sets them **only after a real first start and an in-place update on that base** (ROLL-2 and ROLL-3, both missing today). A field nobody tests is why the value could be ignored.
- `runtime_resolution` believes the field. A new computer on such a base is offered the current release on its first poll, so ZUSE-305's second hop is gone.
- A base bakes the runtime it was certified with, and a stable runtime still needs a verified base that boots it (ROLL-10).
- An old base gets `PrepareLauncher` as a leased step at a safe point. The 60 s sweep is deleted.

---

## 3. Design it twice

### 3.1 The shape of the controller

**A. Level-triggered reconciler over one record.** Each round compares desired and observed and picks one step. Steps are forgotten once their result is a fact.

**B. Operations as rows, with one coordinator.** Pause, resume, update, repair and recreate stay as rows with phases. A coordinator holds the lease, admits one operation at a time, orders them and cancels them.

| | A: one record | B: operations and a coordinator |
|---|---|---|
| Depth | High. Callers know four intents; ordering, retries and causes are hidden. | Medium. Callers still choose operation kinds, and the coordinator must know every phase of every kind to cancel safely. |
| Locality | One function and one table. A wrong decision is a failing row in a unit test. | Decisions stay split between the coordinator and each operation's phases. |
| A message during a sleep | Changes desired; no special case. | Needs a "next operation" marker, which is today's `rustWakeAfterPause`. |
| A crash halfway | Look, then decide again. | Each operation needs its own resume rule, as today. |
| Long work (capture 3 h) | Poor fit alone; needs child jobs. | Natural fit. |
| Audit trail | Needs a separate history table. | The rows are the history. |
| Migration risk | Higher: decisions are rewritten. Shadow mode reduces it. | Lower: reuses the workers. But most existing code stays. |
| Version skew | Old runtimes need a projected directive. | None; the rows are the directive. |
| Provider independence | Equal; both use the provider seam. | Equal. |

**Recommendation: A, borrowing two things from B.** Long work runs as child jobs whose results are facts, and finished steps are kept as history. B fixes the overlaps but not the root problem, which is that each operation has its own idea of what a failure means.

The strongest argument against A is that a wrong rule affects every computer at once. Shadow mode, per-account rollout and exhaustive tests are the answer to that, not optional extras.

### 3.2 Who may restore the previous runtime

**A. The server decides after the fact.** The supervisor reports an exit. The reconciler reads it through the provider's exec, classifies it, and sends `restore`.

**B. The server decides in advance; the supervisor carries it out.** The `swap` command contains a standing order written by the reconciler. The supervisor applies it at most once and reports what it did.

```rust
pub struct StandingOrder {
    pub previous: Sha256,
    pub proof_within_ms: u32,             // 60_000
    pub restore_on: Vec<RestoreTrigger>,  // CannotExec, LauncherRefused, ExitedBeforeProof { times: 2 }, NoProofInTime
}
```

| | A: decide afterwards | B: standing order |
|---|---|---|
| Depth | The guest is trivial, but the server must poll the guest during each swap. | `swap` is one deep command: "end on a version that runs, and tell me which". |
| Locality | All in the server. | The rule is in the server's policy table; only its execution is in the guest. |
| Server restarts during a swap | The computer is down until a worker returns. | Restored within the proof time. |
| New binary runs but cannot reach us | Needs an exec to tell this apart from a crash. | Local proof tells them apart on the machine. |
| Out of memory | Classified later. | Not in the order, so the same version is started again. |
| Migration risk | Every swap depends on exec latency and availability. | The supervisor must be right; fixtures and real process tests cover it. |
| Version skew | An old supervisor restores by itself anyway. | The same. Both must accept a restore as a fact. |
| Provider independence | Needs a prompt exec on every provider. | Needs only a local process. |

**Recommendation: B.** This departs from the brief's wording that only the reconciler decides a rollback. It keeps the intent. The reconciler writes the rule for each swap, the triggers are a closed list with no "anything else", and the supervisor cannot restore without an order. What A adds is purity, and its price is a user's computer staying down whenever our worker is restarting.

`Restore` remains as a server step for the one case an order cannot cover: a version proven earlier that later cannot cold start, which was the 2026-11-24 incident.

The other five deciders in 1.5 lose their authority:

- The runtime's second-start, any-error and exec-failure paths stop restoring when a standing order is active.
- The root helper's recovery after a crash **mid-replace** stays. It finishes or undoes a half-written file and judges nothing. Its result is reported as a fact.

---

## 4. Mapping

Sizes are approximate lines removed, including inline tests, from today's file lengths.

| Existing (1.2) | Becomes | Files | Phase | Lines |
|---|---|---|---|---|
| 1 Workspace state | Projection from the record | `rt/lifecycle.rs` | 3 | 200 |
| 2 Lifecycle operation | Steps; projected for old runtimes | `rt/lifecycle.rs`, `rt/lifecycle/worker.rs` | 3, 6 | 1,000 |
| 3 Provider effect | One effect helper in the driver | `rt/lifecycle/worker.rs`, `rt/recovery/stages.rs` | 3, 5 | 250 |
| 4 Wake after pause | **Deleted**; desired awake | `rt/lifecycle/task_wake.rs` | 3 | 180 |
| 5 Lifecycle and repair jobs | **Deleted**; record lease | `rt/due.rs`, `apps/cloud/src/main.rs` | 3, 5 | 150 |
| Idle, credit, stale, backstop, reconciliation pause | `awake_until`, deadlines, intents | `rt/lifecycle/{idle,stale,backstop,reconciliation_pause}.rs`, five SQL files | 3 | 750 |
| 6, 7 Allocation and guest start | `Create`, `Start`; the row stays as a child record | `rt/allocation.rs`, `rt/allocation/*` | 5 | 600 |
| 8 Storage enrollment | Observed fact `storage` | `rt/startup_binding.rs` | 5 | 0 |
| 9 Repair | `Repair` | `rt/repair.rs`, `rt/repair/worker.rs` | 5 | 650 |
| 10 Recreation | Rule 8 | `rt/recreation.rs`, `rt/recreation/worker.rs` | 5 | 550 |
| 11 Recovery | `Capture` child job | `rt/recovery.rs` | 5 | 200 |
| 12 Restore | `Create { Archive }`, `Start` | `rt/restore.rs` | 5 | 350 |
| 13 Deletion | `Remove`; the tombstone code stays | `rt/deletion.rs` | 5 | 150 |
| 14 Memory recovery | A typed cause for that staging candidate | `rt/lifecycle/memory_recovery.rs` | 5 | 60 |
| 15 Offer | Derived from `Swap` and download facts | `rt/runtime_updates.rs` | 4 | 350 |
| 16 Attempt ledger | Kept; read-only history | `rt/update_attempts.rs` | none | 0 |
| 17 Pin | Observed `running_sha256` and `proven_sha256`; projected | `rt/runtime_updates.rs` | 4 | 150 |
| 18 Launcher gate | Base fact, or `PrepareLauncher` | `rt/runtime_updates/launcher.rs` | 4 | 130 |
| 19 Swap lease | Kept; written only by `grant_swap` | `rt/update_attempts.rs` | 4 | 80 |
| 20 Agent CLI update | **Unchanged** | `rt/harness_updates.rs` | none | 0 |
| 21, 22 Rollback and launch reports in memory | **Deleted**; stored facts | `rt/launch_repair.rs`, `rt/launch_report.rs` | 4, 6 | 600 |
| 23 Root journal | Kept as mechanism | `infra/runtime-update.py`; `runtime-update-launch-repair.py` goes | 6 | 290 |
| 24, 25 Owned journal and probation | Supervisor's swap record | `guest/updates/swap.rs`, `guest/updates/mod.rs` | 6 | 450 |
| 26 Supervisor watchdog | Standing order | `infra/runtime-supervisor.py` | 4 (new bases) | 60 |
| 27 Memory park | Unchanged; observed as `Parked` | `guest/parking.rs` | none | 0 |

Total removed: about 7,200 lines. Added: about 5,800, of which roughly half is tests and fixtures. The gain is not the line count. It is that one place chooses and the rest report.

---

## 5. Phases

One PR, phases as commits. Each can ship alone. `mode` on the record selects behaviour per computer, and moves only while no step or legacy operation is in progress. **Code that a phase replaces is deleted in the next commit, after the phase has run in production.** That is what makes each phase reversible without a schema change.

### Phase 1. Contract, record and step function (about 1,900 added, 0 deleted)

- **Server:** migration 0115, `computer/` with `step`, policy, deadlines and `holds`. Nothing calls it.
- **Protocol:** `computer_control.rs` and fixtures. Python conformance test.
- **Rollback:** redeploy; the table is unused.

### Phase 2. Shadow (about 700 added, 0 deleted)

- **Server:** after each legacy transition, and when a legacy sweep acts, the module builds the record from the legacy rows, computes its decision and compares it with what the legacy code did. A difference is one log line and a counter: `because`, the legacy action, and the computer id. It runs after the legacy transaction commits, in its own short transaction. It performs no provider or guest call and writes only its own tables.
- **Expected differences**, listed up front so they are not noise: message during a pause, sleep during a swap, a refusal treated as a provider failure, probation deaths.
- **Exit:** 7 days in production with every other difference explained.
- **Rollback:** `ZUSE_COMPUTER_CONTROLLER=off`. A shadow error is logged. It cannot fail the legacy write, which has already committed.

### Phase 3. Wake and sleep (about 900 added, 2,300 deleted in the follow-up commit)

- **Server:** wake, start of a retained computer, quiesce, sleep, idle, credit, quiet limit and lost runtime. Uses `LegacyGuest`: today's launch command and lifecycle directive. Refusals become typed causes here, so the ZUSE-302 class is closed before any guest changes.
- **Runtime, supervisor, base:** no change. Old runtimes see the same directives, because they are projected.
- **Order:** staging, owner account, 10% of accounts, all.
- **Rollback:** set `mode` back to `legacy`. The projected operation row is a valid legacy state because the mode changes only between steps.

### Phase 4. Updates and restore (about 1,100 added, 770 deleted)

- **Server:** offer derived from the step, `grant_swap`, demand as an intent, `PrepareLauncher`, the base field believed.
- **Supervisor:** `facts`, `swap` with a standing order, epoch check, `controllerVersion: 1`. The watchdog runs only for a swap that has **no** order.
- **Runtime:** capability `rust-computer-controller-v1`. Reports local proof before contacting the server. Hands the swap to the supervisor when both sides support it; otherwise it swaps itself as today.
- **Base:** a new base with the supervisor and the two manifest fields, certified by a real first start and update. It ships with a runtime release (ROLL-10).
- **Old bases:** `LegacyGuest`. Their watchdog still restores after any death in probation. The server records it as a fact with cause `Unrecognized`, counts one failure for that release, and offers it again.
- **Rollback:** `controller_updates=off` returns to the old offer path. The runtime keeps its own swap code until phase 6, so no computer is stranded.

### Phase 5. Create, repair, recreate, restore, archive, delete (about 1,000 added, 2,700 deleted)

- **Server:** the rest of the step function, with capture and restore as child jobs. Moved one at a time: repair, create, archive and restore, recreate, delete. Delete goes last because its mistakes cannot be undone.
- **Runtime, supervisor, base:** no change.
- **Rollback:** by operation kind. In-progress captures finish under the controller that started them.

### Phase 6. End of the window (about 200 added, 1,400 deleted)

- Delete `LegacyGuest`, the projected directive, server-driven launch repair, and the runtime's own swap and probation code.
- **Condition:** no computer used in the last 30 days runs a base without `controllerVersion`, and at least 90 days have passed since phase 4 reached everyone.
- **Rollback:** redeploy. Nothing is dropped from the database.

---

## 6. Version skew

"New" means it has the phase 4 capability. "Old" means 0.29.3 and earlier, and bases with today's supervisor.

| Server | Runtime | Base and supervisor | Swap done by | Restore decided by | Result |
|---|---|---|---|---|---|
| old | old | old | runtime and helper | six places, as today | today's behaviour |
| old | old | new | runtime and helper | watchdog (no order present) | today's behaviour |
| old | new | old | runtime and helper | as today | works; the new runtime keeps its old path until phase 6 |
| old | new | new | runtime and helper | watchdog | works; this is the state after a server rollback |
| new | old | old | runtime, after `grant_swap` answers the old swap route | guest, reported as a fact | works; cause may be `Unrecognized` |
| new | old | new | runtime and helper | watchdog, reported as a fact | works; `facts` gives an exact cause |
| new | new | old | runtime and helper | guest, but local proof comes first, so an API outage no longer restores | works; one failure source removed |
| new | new | new | supervisor | standing order | target |

Rules behind the table:

- The server picks the guest adapter from what is advertised, never from a version number.
- New commands go only to a supervisor that advertises `controllerVersion`. `Action` and `Outcome` have no fallback variant, so they are not extended (SKEW-13).
- After `restore`, an older runtime runs under a newer supervisor and server. That is the "new, old, new" row, so it is tested like any other.
- An existing base's supervisor is never replaced in place. It is the parent of the running runtime, so replacing it would restart the user's computer. Those computers get the new one through "Update computer".

---

## 7. Test plan

### 7.1 Invariants that become structural

| Invariant | Why it can no longer break |
|---|---|
| COST-12, COST-13 | A step without a deadline cannot be stored (`CHECK`) |
| COST-02, 03, 04, 15, 16 | One `holds` function; every hold has a maximum |
| COST-07, 11 | `GiveUp` and unanswered quiescence both lead to `Sleep` in one table |
| UPD-01, START-7 | Updates come after the awake rule |
| UPD-02 | One step slot; the mailbox guard stays as a second barrier |
| UPD-08, ROLL-7 | Strictness is a base fact the step function reads |
| UPD-15 | "On target, updating, or a typed reason" is a query on one table |
| UPD-17 | `Restore` is reachable from two causes only |
| UPD-18 | A repeated `stepId` returns the recorded outcome |
| KILL-6 | One limit, in the policy table |
| KILL-10 | A silent runtime is a deadline |

The existing tests for these stay until the code they guard is deleted, then move to the new module. ROLL-2, ROLL-3, KILL-11 and SKEW-13 still need the tests their ledgers ask for.

### 7.2 The pure function

- **Enumerate.** Every combination of presence, machine state, runtime state, version relation, swap safety, step state and cause. That is several hundred thousand cases, which is cheap for a pure function. Assert: `check_at` is in the future or a step is returned; no change while an effect is unknown; no `Restore` without its two causes; no `Swap` unless serving and safe; nothing but `Remove` or a look once deleted.
- **Simulate.** A small model of a provider, a guest and two workers. Random order, lost replies, repeated deliveries, expired leases, clock jumps. Assert: it always settles; a machine is never awake past its limit; two workers never both change a machine; each admitted message ends with an awake computer or a visible reason.
- **Replay.** One test per incident: 2026-11-24 (gate refuses), 2026-12-13 (attempt stuck in downloading), 2026-12-21 and 22 (repeated resume), and the sleep during a swap.

### 7.3 Database, guest and contract

- PostgreSQL: claim under contention, a late result with an old epoch, intent and message in one transaction, admission not blocked by a held lease.
- Supervisor with real processes: killed, out of memory in a real cgroup, exits before proof once and twice, silent, exec failure, supervisor restarted mid-swap, stale epoch.
- Fixtures on both sides (2.12). Old fixtures are never edited.

### 7.4 Fast local flows

Branch `swarajbachu/fast-full-tests-on-every-pr` (PR #1235) runs the real API, worker and runtime with a local database through `scripts/fast-flows.sh`. **It cannot test updates or launch failures today.** `crates/cloud/src/local_acceptance/computer.rs` starts the runtime directly through `launch_local`, and its `execute` and `upload` return `Rejected`. There is no supervisor, launcher or helper.

So phase 1 also adds a mode in which the local computer runs the real `runtime-supervisor.py` with the owned layout in a temporary directory. The existing fault switches (`faults.py`: `restart-runtime`, `model`) gain these flows:

1. Message during a pause: one reply, no second send.
2. Sleep is due during a swap: the swap ends first, then the computer sleeps.
3. The same resume delivered twice, with a slow first answer: same version, one reply.
4. A new binary that exits at once: previous version within the proof time, next message answered.
5. A new binary with the API stopped for 2 minutes: the new version is kept.
6. Runtime killed for memory during probation: same version again.
7. Worker killed after submitting a provider call: no second machine.
8. Worker killed during a swap.
9. A new computer takes its first update in one hop.

### 7.5 What still needs staging

- Real wake, sleep, standby and hibernate on each provider, and exec latency on a loaded machine.
- A real base: root helper through systemd, the launcher gate, cgroup memory facts, a cold boot after a swap.
- Memory sleep with the supervisor's epoch check, because resumed memory holds an old epoch.
- The five everyday flows in the real desktop app with screenshots, plus the released app against the new server, before each phase reaches production. Local flows are script checks and do not count as verification.

---

## 8. Decisions for the owner

1. **How long do computers on old bases keep working without "Update computer"?**
   Recommended: at least 90 days, ending only when none has been used for 30 days. We prompt; we never recreate a computer without asking. *For a user:* a quiet prompt on older computers, and no forced restart.

2. **A message arrives while a computer is going to sleep. Finish the sleep first, or cancel it?**
   Recommended: keep "finish, then wake" in this redesign, and add cancelling later. Cancelling needs a runtime change. *For a user:* that message is still slower than others, but it can no longer be left waiting for the next send.

3. **What is the longest a single working turn may keep a computer awake?** There is no limit today (COST-15): a hung tool can run for ever.
   Recommended: 8 hours, the same as background work, then stop the turn, say why, and let the computer sleep. *For a user:* a very long turn ends with a message instead of using hours silently.

4. **A computer runs out of memory three times in ten minutes. What does the user see?**
   Recommended: stop, sleep the computer, and say "This computer ran out of memory", with Retry and the larger size. *For a user:* a clear reason instead of a chat that keeps restarting.

5. **An update fails and the previous version is restored. Do we tell the user?**
   Recommended: no notice, because work continues. Show it in the computer's details, and alert us after two failures of one release. *For a user:* nothing changes.

6. **A computer cannot be started at all. May we rebuild it from its last backup by ourselves?**
   Recommended: only if the machine is gone and the backup is verified. If the machine still exists, ask first, because newer work may be only on it. *For a user:* a rebuild can lose work since the backup, so they choose.

---

## 9. Risks and open questions

**Risks**

- **One wrong rule reaches every computer.** Answered by shadow mode, account-by-account rollout and enumeration tests. Not fully removed.
- **Two controllers during the migration.** `mode` is checked in the same transaction as every lifecycle write. Each legacy writer needs that guard: at least eight pause writers and 11 insert sites. A missed one is the likeliest serious bug, so phase 2 includes a source test that finds unguarded writers.
- **The projection is a contract.** Apps, old runtimes, billing and support read `state`, `status_code` and `rustLifecycleOperation`. Changing a word there breaks a released app. Shadow mode compares projected values too.
- **The supervisor is long-lived.** A bug in its swap code stays on every computer made from that base. This is why its command set is small and phase 4 waits for a certified base.
- **Provider effects cannot be fenced.** A very late provider request can still land after a new owner looked. Settle time makes this unlikely; the auditor catches the rest.

**Not determined from the code**

- **Why #871 discards the base's compatibility value.** The change and its test imply the value was not trusted without a check on the machine. If a published base claims it wrongly, believing the field would repeat 2026-11-24. Before phase 4, query the production bases for the field.
- **Whether the engine can open its store before enrollment** (2.11).
- **Whether every provider lets the supervisor read its cgroup's `memory.events`.** Without it, memory kills are reported as `Killed`. The action is the same; the message to the user is vaguer.
- **How many live computers run which base and supervisor.** The size of the window depends on this. No production data was read for this design.
- **Real exec latency per provider.** The 45 s cap comes from today's repair call.
- **Whether 60 s is enough for local proof** on the smallest machine with a large store. Phase 2 should record the time to healthy first.

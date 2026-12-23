# One controller per cloud computer

Status: phases 1 to 5 are in the code (PR #1237) and off by default: a computer is compared or taken over only when the rollout table names it (section 5). **As built** notes say where the code differs from the plan; where they disagree with the text around them, the note is right. Tracks ZUSE-306 (track B). Code references are to main `d6f30a138` (0.29.3), read on 2026-12-22. The description of today's code comes from reading it, not from measuring it; numbers marked "about" are estimates from file sizes.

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

**As built.** The worker calls `Controller::take`, `confirm`, `renew` and `finish` (`computer/takeover.rs`) for computers in `controller` mode and `compare_once` (`computer/shadow.rs`) for those in `shadow` mode. Intents and facts are read from the older code's rows at each turn (`computer/legacy.rs`, `snapshot.sql`) instead of being written by its 25 callers. No caller can forget to report, and nothing has to be converted when a computer changes mode.

Everything else is private: the record, the step function, the policy and deadline tables, leases and effects. The deletion test passes: without this module, its logic returns to the 11 files that insert operations today.

Two seams have more than one adapter and are therefore real:

- `Provider` (`providers/contract.rs`), unchanged. Quirks such as `completes_sleep`, `runtime_ready` and `memory_sleep` stay behind it.
- `Guest`, new: `facts`, `start`, `stop`, `swap`, `restore`. Its adapters are `ControlGuest` (new supervisors), `LegacyGuest` (today's launcher, helper and repair commands), and an in-memory guest for tests.

### 2.2 The record

New table, migration `0115_computers.sql`. The file is the reference; in outline:

| Part | Columns |
|---|---|
| Identity | `workspace_id`, `generation`, `mode` (`legacy`, `shadow`, `controller`; default `legacy`) |
| Desired | `desired_presence`, `desired_reason`, `desired_revision`, `desired_base`, `update_urgency`, `awake_until` |
| Observed | `observed` (JSON: machine, runtime, versions, storage, swap safety, guest abilities, each with its time where age matters) |
| Step in progress | `step` (JSON: id, kind, version, effect, startedAt, deadlineAt) |
| Last failure | `failure` (JSON: cause, count, firstAt, at, repaired, givenUp) |
| Scheduling and fencing | `epoch`, `lease_token`, `lease_expires_at`, `due_at` |

`machine_state`, `runtime_state`, `running_sha256` and `failure_cause` are **generated from the JSON**, so a query and the controller cannot disagree.

A second table, `zuse_rust_computer_steps`, appends one row per finished step: cause, times and epoch, kept 30 days. It answers "why did this computer do that" and never drives anything. Both tables follow the grants pattern from migration 0100 and are removed by account deletion.

Two checks turn habits into database rules: a step without a numeric `deadlineAt` cannot be stored, and neither can a computer wanted awake without an `awake_until`.

**Why a new table and not more columns.** Admission locks the workspace row on every message. The reconciler's bookkeeping (lease, observations) should not contend with it. Only a visible change locks both, in the existing order: control owner, workspace, **computer**, operation, job.

**What it reuses or replaces:**

| Existing | Becomes |
|---|---|
| `api_cloud_workspaces.state`, `desired_state`, `runtime_state`, `status_code` | (As built: still the source, see 5.1.) Projection, written by one function in the same transaction. Apps keep reading the same words. |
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

**Idle is a time, not a sweep.** `awake_until` is computed by one function, `holds(work, limits, now)`:

```rust
pub struct Work {
    pub last_activity: Millis,
    pub turn: Option<Span>,               // working only; waiting for a person is not here
    pub background: Option<Span>,         // a Span is when it started and last made progress
    pub undelivered_since: Option<Millis>, // oldest message the runtime has not taken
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
    pub check_at: Millis,      // always set: when to decide again if nothing happens
    pub because: Because,      // typed, logged, compared in shadow mode
}
```

`Observed` and `Step` are in `computer/record.rs`. The steps are `Look`, `Create`, `Wake`, `Start`, `Quiesce`, `Sleep`, `PrepareLauncher`, `Swap`, `Restore`, `Repair`, `Capture`, `Remove` and `GiveUp`. Points that matter to a reader:

- A machine is `Absent`, `Starting`, `Running`, `Standby` or `Asleep`. Not knowing is the absence of a fact, not a sixth state. The provider adapter decides which of its states count as asleep.
- **`Look` never occupies the step slot.** It reads a fact from the machine, from the guest, or from our own records (`Look(Records)`: did the child job report, is there an archive). A guest that does not answer is a fact too (`Unreachable`).
- A timed-out step is reported as `StepOver(cause)` with `check_at = now`. The caller records that failure and decides again, so `step` stays pure.
- Facts are stamped. A machine fact older than 60 s is not enough to change a machine on.

Rules the simulation added, each with the run that found it:

- **An open wish does not run out.** `awake_until` is about a computer nobody uses. `wished_at` marks a wish that was never met; it stays open until the computer serves, bounded by the limits below and by 4 hours for a rebuild. Before this rule a capture longer than an hour ended the wish, the computer counted as idle, and the message that asked was dropped (seed 8, a controller fault).
- **A start whose answer was lost may have done work** (`maybe_working`). Such a machine is slept and our records are asked before it is removed or replaced. Before this rule it could be removed with work that was in no archive.
- **A new wish clears an old give-up, for an archive too.** A computer that could not be woken and was then archived was never backed up or removed (seed 146). An archive that was given up on stays so until somebody asks again.
- **A machine call that is overdue is judged only by a look taken after its deadline**, and giving up needs a look from the last minute. Before this rule an answer that came late, or a worker that had been away, ended in giving up beside a new machine that kept running (seed 1523).
- **A machine the provider calls missing is looked for**, whatever is wanted. Before this rule its sleep was asked for every five minutes for ever (seed 1909).
- **A delete sees a create through.** Before this rule a chat deleted while its machine was being created left that machine running (seed 933).
- **A repair whose request got lost does not count as the one repair.** The limit on the whole way to serving still bounds it (seed 1346).
- **An update that failed says nothing about the version that was put back.** Before this rule a late report could replace the working version by the one before it (seed 9033).
- **Our records are asked before a computer's work is called gone.** Before this rule a lost capture report ended in giving up beside a verified archive (seed 71644).
- **An archived computer keeps its sleeping machine until `keep_until`**, the present one day. The first version of this design had left that out.

Rules, in order:

1. **A machine call with an unknown outcome:** look, after it had 90 s to settle. Never submit a second change on top of an unknown one.
2. **A step in progress:** wait until its deadline, then it is over with its timeout cause. A step that no longer serves the goal gives way (a start, when the computer should sleep). A swap never gives way, except to deletion.
3. **Then by goal:**

| Goal | Steps |
|---|---|
| Deleted | `Remove`. Needs no guest. |
| Asleep, or awake time is over, or we gave up | `Quiesce` if serving, then `Sleep`. Unanswered quiescence still sleeps (COST-11). This goal **never gives up**; it retries with backoff. |
| Archived | `Quiesce { full }`, `Sleep`, `Capture`, `Remove`. If nothing was ever enrolled, `Remove` directly. |
| A new base | The same, then `Create` from the archive, then `Start` |
| Awake | `Create`, `Wake`, `Start`, whichever is missing; failures go through the policy table (2.5) |
| Awake and serving | If a better runtime is staged and `swap_safe` is `Safe`: `PrepareLauncher` or `Swap` |

A capture always starts from an asleep computer, as a child job that wakes and sleeps the machine it reads. A computer parked in memory is woken first, because its memory holds work that is not on disk as a clean stop.

**One limit covers the whole way to serving.** `unmet_since` is when a computer that is wanted awake stopped serving. After 10 minutes (30 from an archive) the controller gives up, whatever mixture of causes used the time. When the runtime runs but cannot reach us the limit is 1 hour, so our own outage does not put working computers to sleep.

**As built, a runtime that is gone.** The rows only show that a runtime's credential ran out. That can be its end or an outage of ours. The controller counts from its own first look: after three more minutes of silence the runtime counts as not started, so it is started again when somebody waits, and the computer sleeps when nobody does. After an outage every runtime therefore has three minutes to come back. If only the API is down while the worker runs, a computer is acted on about as early as the older code does.

**As built, a wish has one chance.** When a computer is put to sleep because nothing holds it any more, everybody who asked up to then counts as answered (`answered`). A message that no runtime ever takes keeps its computer awake for at most an hour, and does not wake it again. A later message does. The same holds for a computer the older code had put to sleep before a takeover.

Because updates are considered only for a computer that already serves, an update can never stand between a message and its turn (START-7, UPD-01). Because there is one step slot, sleep and swap cannot overlap.

### 2.5 Typed causes and the policy table

`crates/protocol/src/computer_control.rs` defines the wire half (what a guest can report). The server adds provider and authority causes.

| Cause | Evidence | Action | Limit, then |
|---|---|---|---|
| `BinaryCannotStart` | exit 126/127, exec error, launcher refuses the version | Restore the previous version if there is one, even when this version was proven here (2026-11-24) | 1, then sleep and show. Phase 4 adds: 2 per release, then stop offering it. |
| `HealthProofFailed` | exited by itself twice, or silent past the proof deadline, before local proof. A crash by its own fault (such as SIGSEGV) counts as an exit. | Restore. If this version was proven here before, `Repair` instead. | Same |
| `ResumeUnconfirmed` | supervisor code `runtime_supervisor_resume_unconfirmed` | Look, then deliver the same start again. **Never touch the binary.** | 10 min, then sleep and show |
| `GuestBusy` | repair, recovery or restore in progress in the supervisor | Look, then the same step | 10 min |
| `GuestFenced` | supervisor identity mismatch, runtime revoked | Look; if the generation is current, `Repair` | 1, then show |
| `OutOfMemory` | killed, and the service cgroup's `oom_kill` count rose | Start the same version | The third within 10 minutes, also when it served in between: sleep and show `cloud_computer_out_of_memory`. As built: the supervisor makes these starts by itself; once it stops, the server asks it why before it starts the runtime again. |
| `Killed` | any other signal, or Rust panic exit 101 after proof | Start the same version | 3 in a row, then `Repair` once |
| `ProviderUnavailable` | timeout, 5xx, rate limit | Same step, with backoff | 10 min |
| `ProviderOutcomeUnknown` | the call may have been accepted | Look; resubmit only when proven not done | 90 s settle, 10 min |
| `ProviderRejected` | provider refused the request | Give up | At once |
| `MachineMissing` | not found | Look again. Once the machine is seen to be absent: create from a verified archive, else show. | 3 |
| `NetworkNotReady` | setup or start could not reach a required host | Same step, with backoff. Never a repair. | 10 min, then show Retry |
| `ServerUnreachable` | the runtime runs but cannot reach our API | Nothing on the guest; it retries itself | 1 h, then sleep. Not evidence about the binary. |
| `CredentialExpired` | authority refuses the stored identity | Issue a new boot grant for this generation, `Start` | 1, then show |
| `StorageNotAttached` | storage missing, or a different incarnation | `Look(Guest)`, then start again | 3, then show. Never a new empty store. |
| `LauncherUnproven` | old base with no verified gate | `PrepareLauncher` | 5, then no more updates until recreation. The computer keeps working. |
| `QuiesceUnanswered` | no receipt in 120 s | `Sleep` anyway. Before a capture, which needs the receipt: ask again. | Capture: 3, then show |
| `Unrecognized` | anything else | Same step again; log the exact code | 10 min, then show |

`launcher_runtime_hash_mismatch` is `Unrecognized`, not `BinaryCannotStart`. It says that the server's pin and the file differ, not that the file cannot run, and today's launch path does not restore for it either.

A start that times out is `ResumeUnconfirmed`. Time alone is never evidence about a binary.

Rules that make this safe:

- **Only `BinaryCannotStart` and `HealthProofFailed` lead to `Restore`.** A unit test walks every cause and asserts this (UPD-17).
- **`Unrecognized` never restores.** A new supervisor code read by an old server falls here, so version skew fails towards doing less.
- **Each give-up sleeps the machine first.** No row ends with a machine left running (COST-12). It stays given up until a new intent arrives, so it cannot loop.
- **The classifier is one function** from a guest report to a cause, tested with the shared fixtures. `launch_report::classify`, `launch_failure`, `provider_error` and `resume_failure_terminal` go away in phase 3. Until then a test checks that both restore for the same codes.

### 2.6 Lease and fencing

**Claim** (short transaction, no I/O):

```sql
UPDATE zuse_rust_computers SET epoch = epoch + 1, lease_token = $1, lease_expires_at = $now + 60000
WHERE workspace_id = (
  SELECT workspace_id FROM zuse_rust_computers
  WHERE mode = 'shadow' AND due_at <= $now   -- phase 3 adds 'controller'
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

**As built.** The lease is renewed while a provider or guest call of the older code runs, and `confirm` repeats the decision under the workspace lock before anything is started. The epoch check in the guest exists for `swap` only, because that is the only command sent there yet.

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
| Wanted awake until serving, all steps together | 10 min | `RESUME_FAILURE_DEADLINE_MS`, `RELAUNCH_AFTER_MS`, `ALLOCATION_START_DEADLINE_MS`, stale sweep |
| The same, from an archive | 30 min | `LAUNCH_DEADLINE_MS` |
| The same, while the runtime runs but cannot reach us | 1 h | none |
| Start or repair, one try | 3 min | `READINESS_WINDOW_MS` |
| Capture | 3 h | `CAPTURE_LIMIT_MS` |
| Swap: local proof | 60 s | second-start rule, `UPDATE_ROLLBACK_WAIT` |
| Swap: server sees the new version | 10 min, then `Look`, never a restore | `UNCONFIRMED_AFTER` |
| Download without progress | 5 min, counted **from the first byte** | `IN_FLIGHT_DEADLINE_MS` |
| Runtime silent | 3 min, then `Look(Guest)` | `LOST_RUNTIME_GRACE_MS` |
| Idle | account setting | idle sweep |
| Quiet limit | 1 h | `BACKSTOP_GRACE_MS` |
| Working turn | 20 min without progress, 8 h in total (decision 3) | none |
| Background work | 30 min without progress, 8 h in total | `MAX_DEFAULT_MS` |
| Message not taken by the runtime | 1 h | none |

Running-limit renewal becomes part of the `check_at` of a held computer, only where the manifest says `running_limit`.

**One sweep stays on purpose.** Provider reconciliation compares the provider's list with the database. It must stay independent, because it catches bugs in this controller. It loses its own pause path: it writes facts and an intent. A machine we own that is awake with no reason still raises the cost alert, and it may still sleep a machine whose record is broken. It is an auditor, not a second controller.

### 2.9 Intents

| Caller | Intent | Effect |
|---|---|---|
| Message admitted | `NeedAwake { reason }` | desired awake, `due_at = now`; same transaction as the message |
| Idle time reached | none | `awake_until` is a deadline the step function reads |
| Pause; no credit; quiet limit | `WantAsleep { reason }` | desired asleep |
| Archive, unarchive | `WantArchived`, `NeedAwake` | |
| Delete | `WantDeleted` | revokes credentials in the same transaction, as today |
| "Update computer" | `WantBase { release }` | desired base, and awake |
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
 "launcherCompatibility":1}
```

`outOfMemory` comes from comparing the service cgroup's `memory.events` `oom_kill` before and after the child. Agent processes are in their own slice (KILL-9), so their kills are not counted. Where the cgroup is unreadable the field is absent, which means "unknown", never "no".

**Commands:** `start {version}`, `stop {full}`, `swap {to, order}`, `restore {to}`. All carry `{generation, epoch, stepId}`. All are safe to repeat: the same `stepId` returns the recorded outcome. Every refusal is one stable code in the **answer**, not on stderr, so `rt/repair/worker.rs`'s lost error text cannot recur.

**Restarting a killed runtime stays in the supervisor** (KILL-3, 4, 6). This is a standing instruction given with `start`: "if killed, start the same version again, at most 3 times in 10 minutes". It chooses no version and changes no desired state. Moving it to the server would turn a 1-second recovery into a lost-contact timeout.

**As built.** The supervisor announces `controllerVersion: 1` and serves `facts` and `swap`. `start`, `stop` and `restore` are refused with `computer_control_action_not_served`: starts and stops still go through today's launch command and directives. The server does not read `facts` yet; it learns the outcome of a swap from the runtime that serves afterwards. The order travels in the swap lease the runtime already asks for. The runtime hands it to the supervisor, which stores it in `runtime-updates/order.json`; the runtime writes how far it got to `proof.json` beside it. While an order for its own version is in progress in the same boot, the runtime never rolls itself back.

What the supervisor restores for:

| Seen before the proof | Answer |
|---|---|
| Exit 126 or 127 | Restore, `cannot-exec` |
| Another exit, and the process never reported that it started | Restore, `launcher-refused` |
| Exit or crash signal after it started | Start again once, the second time restore, `exited-before-proof` |
| Alive and silent for 60 s | Restore, `no-proof-in-time` |
| Killed, out of memory, exit 0, or waiting for our server | Never a restore |

### 2.11 Health proof

Two proofs, because they answer different questions:

- **Local proof:** this binary runs on this machine. The process started, opened its storage and engine, and opened its local socket. It needs no network. The runtime reports it to the supervisor.
- **Serving proof:** the computer is usable. The server saw this version enroll or attest for this generation.

Only the absence of **local** proof is evidence against a binary. Missing serving proof is `ServerUnreachable`, `CredentialExpired` or similar. `proven_sha256` is set when the server has seen both.

**As built.** Local proof is storage committed on the computer and the local socket open, reported before the server is contacted to commit storage. A runtime that waits for the server says so, and that is not silence.

This requires moving the health report in `apps/cloud-runtime/src/main.rs` ahead of enrollment. The engine is adopted after storage commit today, so phase 4 must first confirm that the engine can open its store without the server's answer. If it cannot, local proof ends at "opened the storage journal and answered its capability check", which is weaker but still needs no network.

### 2.12 One contract

- **Types:** `crates/protocol/src/computer_control.rs`, the only definition.
- **Fixtures:** `crates/protocol/fixtures/computer-control/v1/*.json`. Each has the frame, `valid` or the exact refusal code, and for failures the expected `Cause`.
- **Conformance:** a Rust test encodes and decodes every fixture. `infra/cloud/tests/computer-control.py` sends the same files through the parser of the real `runtime-supervisor.py`. The parser is in that file and not beside it, so every base builder that ships the supervisor ships it too. A new fixture that only one side understands fails CI.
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
    pub exits_before_proof: u32,          // 2
    pub restore_on: Vec<RestoreTrigger>,  // CannotExec, LauncherRefused, ExitedBeforeProof, NoProofInTime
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

The owner decided on 2026-12-22 to ship this within about a day instead of one PR per phase over weeks. **Phases 1 to 5 are one PR (#1237), switched on per computer. Phase 6, the deletion, is a second PR that merges only after every computer has run under the controller.** The phase texts below stay as the description of the content; where they name separate PRs or a 48 hour shadow period, 5.1 to 5.3 replace them.

### 5.1 The older operations are the hands

The controller does not repeat the provider and guest calls of the older code. It decides, and moves the older code's own operation and job rows one step further under its lease:

```
rows ─▶ step(desired, observed, now) ─▶ plan ─▶ start / continue / replace one older operation
```

- **One actor per computer.** Taking a computer over writes `rustComputerController` into its `request_config` in the same transaction as the mode. Every older worker and automatic decider skips a computer that has it. Tests run the older workers against a controlled computer and expect no change, and a source test lists every file that starts an operation, so a new one fails CI until somebody has looked at it.
- **The marker is what counts, not the record.** If the record says `controller` and the marker is missing, the older code runs the computer and the controller does nothing until the next look at the rollout has put the two in line. A step of a rebuild and the start of a backup look at the marker again under the workspace lock.
- **Outside the fence on purpose:** the sweep that sleeps computers of an account without credit and the one that ends silent turns. They state a wish or a fact about a turn; the controller then acts on it.
- **Going back is one row.** The rows stay as the older code wrote them, so it goes on where the controller stopped. An older server does not know the marker and simply runs the computer, so a server rollback works once no newer worker is left (5.2).
- **Children keep their own phases.** Rebuild, repair, archive, delete and create run their existing steps and deadlines. Only the controller moves them on.
- **Kept as is:** the server's launch repair (`rt/launch_repair.rs`) restores for the same codes as `BinaryCannotStart`, and only for those.

### 5.2 Who runs which computer

`zuse_rust_computer_rollout` holds a mode per computer, per account or team, or for all; the narrowest wins and no row means `legacy`. One row in `zuse_rust_computer_switch` stands over it:

| `computer-switch --set` | Effect |
|---|---|
| `off`, also when never set or unreadable | Every computer is run by the older code, and nothing here reads a workspace |
| `shadow` | Nobody is taken over; `controller` rows are compared |
| `on` | The table (`computer-mode`) decides |

- **Why in the database:** an environment value is per process. While a deploy replaces processes, two of them could disagree and move computers to and fro.
- **It counts at the next claim.** Every claim reads the switch in the same statement, so no worker takes a computer after it was thrown.
- **Going back always works.** The command gives the computers back itself, without a worker, and fails with their names while one is left. Each computer has its own transaction; a bad row, a busy row or a missing workspace holds up no other. Going back asks nothing of the computer's own rows.

**Before going back to a server without the controller** (before migration 0115): run `computer-switch --set off` with the newer server's image and wait for `"held":[]`. An older worker does not know the marker, so an older and a newer worker must never run together while the switch is `on`. The deploy stops the old worker container before it starts the new one, but that is not a guard for a worker started by hand.

**The schema after such a rollback:** the older server runs on it; it reads neither the new tables nor the migration ledger. The older tree's `database.py` refuses: `apply` ends with `zuse_schema_unknown_migration`, `check` with `zuse_schema_manifest_mismatch`, and both write nothing. Use the newer tree's `database.py` there. No deploy step runs it by itself.

**A computer is taken over only if its runtime and supervisor announce `rust-computer-controller-v1`.** Until then a `controller` row has the effect of `shadow`, and the report counts it as `waitingForNewBase`. A restore takes the enrollment away; until the new machine's runtime has enrolled, nothing is known about it and whoever runs the computer goes on. No production computer announces it today: a new base and a runtime that ship with this change come first.

### 5.3 What replaces the long shadow period

- `computer-differences` lists what the controller would have done differently, by kind, with an example computer. Known and wanted differences are marked `expected`.
- The simulation runs every kind of step, with lost, late and doubled answers, bad releases, dead machines and clock jumps, over thousands of seeds, and fails if a kind of step hardly occurs.
- Sequences of rows as the older code writes them are replayed through the controller: sleep and wake, a message during a sleep, an update, a failed update and its restore, a start confirmed late, a start that never succeeds, repair, rebuild, archive and delete. They are recorded from the older workers running against a fake machine (`crates/cloud/src/computer/replay/`), not in production. A database test records them again and fails when the older code no longer does the same. The machine sleeps by a full stop in them; memory sleep is not covered.
- The same ten operations run under the controller against the same fake machine, with the older workers trying to act after every turn. The calls to the machine must be the same as the older code's, in the same order.
- **What `different` means.** Only something the older code has not begun: its sweep comes round a little later and does the same. The report shows such a difference with a short `longestMs`. Work the older code is in the middle of is not reported when the controller, in its place, would see it through: a repair a person asked for, a rebuild without a machine, a swap that is made and not yet confirmed, an admitted archive. A replay test holds this for every recorded sequence.
- **A takeover starts from what the older code tried.** A start it gave up on (`rustResumeFailure`) stays given up until somebody asks again.

**Order:** shadow for all and read the report; new base and runtime; one own computer in `controller`; one team; all. Go back at the first unexplained difference.

### Phase 1. Contract, record and step function (0 deleted)

- **Server:** migration 0115, `computer/` with `step`, policy, deadlines and `holds`. Nothing calls it.
- **Protocol:** `computer_control.rs` and fixtures. Python conformance test.
- **Rollback:** redeploy; the table is unused.

### Phase 2. Shadow (about 700 added, 0 deleted)

- **Server:** after each legacy transition, and when a legacy sweep acts, the module builds the record from the legacy rows, computes its decision and compares it with what the legacy code did. A difference is one log line and a counter: `because`, the legacy action, and the computer id. It runs after the legacy transaction commits, in its own short transaction. It performs no provider or guest call and writes only its own tables.
- **Expected differences**, listed up front so they are not noise: message during a pause, sleep during a swap, a refusal treated as a provider failure, probation deaths.
- **Exit:** hours, not the 48 first planned (5.3). Every difference outside the list above is explained.
- **Rollback:** `computer-switch --set off`. A shadow error is logged. It cannot fail the legacy write, which has already committed.

### Phase 3. Wake and sleep (about 900 added, 2,300 deleted in the follow-up PR)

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
- **Rollback:** the computer's mode, as in every phase. The runtime keeps its own swap code until phase 6, so no computer is stranded.

### Phase 5. Create, repair, recreate, restore, archive, delete (about 1,000 added, 2,700 deleted)

- **Server:** the rest of the step function, with capture and restore as child jobs. Moved one at a time: repair, create, archive and restore, recreate, delete. Delete goes last because its mistakes cannot be undone.
- **Runtime, supervisor, base:** no change.
- **Rollback:** the computer's mode. An operation in progress goes on under the older code.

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

**As built, one gap.** If a computer is moved from a runtime that knows the standing order back to one that predates it, the older runtime writes no proof stage. The supervisor then judges by the older journal and healthy commit, and an outage of ours during that one swap can still restore the previous version, as today.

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

- **Enumerate.** Every combination of presence, machine state, runtime state, version relation, swap safety, step state and cause. That is more than a million cases, which is cheap for a pure function. Assert: `check_at` is in the future or a step is returned; no change while an effect is unknown; no `Restore` without its two causes; no `Swap` unless serving and safe; nothing but `Remove` or a look once deleted.
- **Simulate.** A small model of a provider, a guest and two workers. Random order, lost replies, repeated deliveries, expired leases, clock jumps. Assert: it always settles; a machine is never awake past its limit; two workers never both change a machine; each admitted message ends with an awake computer or a visible reason.
- **Replay.** One test per incident: 2026-11-24 (gate refuses), 2026-12-13 (attempt stuck in downloading), 2026-12-21 and 22 (repeated resume), and the sleep during a swap.

### 7.3 Database, guest and contract

- PostgreSQL: claim under contention, a late result with an old epoch, intent and message in one transaction, admission not blocked by a held lease.
- Supervisor with real processes: killed, out of memory in a real cgroup, exits before proof once and twice, silent, exec failure, supervisor restarted mid-swap, stale epoch.
- Fixtures on both sides (2.12). Old fixtures are never edited.

### 7.4 Fast local flows

Branch `swarajbachu/fast-full-tests-on-every-pr` (PR #1235) runs the real API, worker and runtime with a local database through `scripts/fast-flows.sh`. **It cannot test updates or launch failures today.** `crates/cloud/src/local_acceptance/computer.rs` starts the runtime directly through `launch_local`, and its `execute` and `upload` return `Rejected`. There is no supervisor, launcher or helper.

So the pull request before phase 3 adds a mode in which the local computer runs the real `runtime-supervisor.py` with the owned layout in a temporary directory. The existing fault switches (`faults.py`: `restart-runtime`, `model`) gain these flows:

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

**Open after phases 1 to 5**

- The 8 hours of a working turn count from its start, or from the wake after it waited asleep for an answer. Heartbeats do not move them. At the end the computer sleeps, and the turn is not ended with a message of its own yet (decision 3).
- The server reads the supervisor's `facts` only before it starts a lost runtime again, so the cause it shows for a failed swap is less exact than the supervisor's.
- Nothing of this has run on a real provider or in the real app.

**Not determined from the code**

- **Why #871 discards the base's compatibility value.** The change and its test imply the value was not trusted without a check on the machine. If a published base claims it wrongly, believing the field would repeat 2026-11-24. Before phase 4, query the production bases for the field.
- **Whether the engine can open its store before enrollment** (2.11).
- **Whether every provider lets the supervisor read its cgroup's `memory.events`.** Without it, memory kills are reported as `Killed`. The action is the same; the message to the user is vaguer.
- **How many live computers run which base and supervisor.** The size of the window depends on this. No production data was read for this design.
- **Real exec latency per provider.** The 45 s cap comes from today's repair call.
- **Whether 60 s is enough for local proof** on the smallest machine with a large store. Phase 2 should record the time to healthy first.

# Silent machine cost: cloud computers that never sleep

A cloud computer stays awake, and bills us or the user, with nobody using it and nobody told.

## Symptom (what the user saw)

- Usually nothing. That is the whole problem: the app shows a quiet chat, while
  the provider bills a running machine for hours, days or weeks.
- When it is seen, it is seen through money. The owner's plan ran out
  (`usage_hold` cap reached, then every send refused with 403). Usage showed
  awake hours on chats nobody had touched. The provider bill was mostly
  standby RAM.
- Sometimes it shows the other way round. A chat stuck in "launching" for 7
  days, a computer that could not be archived ("This computer is pausing,
  archiving or waking") or an Intern question left unanswered while the
  computer stayed up for 15 hours.

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-11-12 to 18 | found 2026-11-18 | Two staging computers ran 24/7 for 5 days. Terminal `outcome-unknown` turns from a replaced generation still counted as live in `idle_candidates.sql`, `idle_deadline.sql` and `idle.rs BUSY`. A `credential_mismatch` renewal race looked like a dead runtime. | #240 (`6bc8684cb`): outcome-unknown counts as finished; quiesce timeout sleeps without a receipt; max-quiet-awake backstop (`awake.sql`, idle + 15 s + 1 h). |
| 2026-11-18 | #241 (`32e27edf7`) | Nothing compared the provider's machine list with the database, so a machine the DB thought was asleep could run forever. | Provider reconciliation pass every 20 min, a 10 min confirmation window, a daily cost check and `zuse_rust_operator_alerts`. |
| 2026-11-17 | #226 (`d46c07347`, on main 2026-11-18) | Archiving a chat left its computer running. | Archive sleeps now and deletes the machine after 7 days. |
| 2026-11-20 | #284 (`1068b96ee`) | First production starts hung with no machine and no visible failure. Runtime updates stuck in `downloading`. | 10 min allocation start deadline that fails visibly with Retry/Delete; 30 min update deadline. |
| 2026-11-18 to 25 | #368 (`92cef3ff6`) | A chat sat 7 days in lifecycle phase `launching` (paused row, resume op never finished, job failed); Archive and wake refused forever. | `settle_stale_lifecycle` sweep settles ops past the 10 min deadline to sleep. |
| 2026-12-02 | #512 (`46558ec24`) | 5 prod and 4 staging archived computers ran for 1 to 3 weeks after a failed archive backup and burned the owner's plan. `facts.sql` treated an `uploading` recovery row as in flight forever, so reconciliation said "expected". Idle sleep and the backstop never look at `archived` rows. | Backup counts as in flight only while its job is pending/running and recent; failed capture parks the source; `cost:awake-quiet` alert after 6 h. Machines hibernated by hand (`/root/awake-audit-20261202/`). |
| 2026-12-02 | #513 (`cd62d2adf`) | The user was billed for that machine time. | Settlement drops segments the lifecycle had asleep; `billing-credit` operator command. |
| 2026-12-02 | #528 (`90bcd2c62`) | Turns stayed `running` 4.9 h and 17.8 h after their agent died and held computers awake as `live-turn`. | Runtime heartbeats only while the run is alive; server fails a silent turn as `stalled` after 20 min; engine stall watchdog. |
| 2026-12-03 | #547 (`4003cbca3`) | Idle sleep used Boxd standby (RAM billed while asleep): about 73% of the Nov 19 to Dec 2 bill. | Hibernate on idle sleep by default (`ZUSE_CLOUD_BOXD_SLEEP_MODE`). |
| 2026-12-07 | #652 (`e3590d60e`) | Prod `workspace_5a72faaa`: machine running with no runtime while allocation looped past attempt 400. | Enrolled runtime that never comes online in 10 min fails `cloud_runtime_start_overdue` and pauses the machine in the same transaction. |
| 2026-12-07 to 08 | #695 (`a9491e0af`), #696 (`660dc5dc4`) | ~325 h of standby in the prod export; nothing ever moved standby to hibernation, and every check counted standby as asleep. See `internal-docs/cloud-standby-cost.md`. | Opt-in standby backstop in reconciliation; `cost:standby` and `cost:meter-drift` alerts; `Provider::completes_sleep` so standby is not a finished sleep in hibernate mode. |
| 2026-12-09 | #738 (`3fecd0433`) | Sleeping archived computers were about a quarter of the Boxd bill (57 in prod). | Retention cut from 7 days to 1 day (migration 0070). |
| 2026-12-10 | #781 (`00c731dfc`) | Opposite failure: the computer slept under 6 running background agents. | Background work reports with a 30 min stall bound and an 8 h maximum, so "awake for work" is still bounded. |
| 2026-12-12 | #823 (`90aee0332`) | The app did not show a sleeping computer as sleeping and kept polling it. | Show Sleeping with Wake; stop polling a sleeping computer. |
| 2026-12-16 | #979 (closed, not merged) | A relayed Intern call had no execution row, so idle sleep could pause the computer under it. | Closed: it would have held the computer awake for any unanswered call until the backstop. #981 moved Intern calls off the main runtime instead. |
| 2026-12-16/17 | #1042 | An Intern question nobody answered ("Where should we start?", prod `workspace_2ed93b9e…`, 11:58Z) kept its computer awake for 15 h. Root cause: the engine's `is_active` (`sessions.rs`) counted `AwaitingInput` as active, and every busy check reused it or copied it. The runtime posted `runtime/activity` while any run was alive (a waiting run ticks every 15 s), heartbeat `waiting-input` commands every minute, and `waiting-input` was busy in `idle.rs BUSY`, `idle_candidates.sql`, `idle_deadline.sql`, `awake.sql` (`live-turn`, so even the backstop said Never), `keep_running.rs BUSY_COMPUTERS`, `reconciliation_pause.rs` and reconciliation `facts.sql` (`activeTurn`). | One definition: `is_working` (Working only). The activity beat uses `latest_working_run_alive_at`; `heartbeat_due` skips `waiting-input`; every busy predicate drops it; a repeated waiting report records no activity and keeps `updated_at` (covers old runtimes). Memory sleep keeps the waiting turn (`settle_retained_turns` skips it) and an answer is a waking send that resumes the same turn. Tests: `idle/tests.rs` `waiting_for_an_answer_never_keeps_a_computer_awake`, the waiting-input case in `idle_deadline_respects_recent_work_busy_states_scope_and_durable_pause`, backstop matrix rows now `Normal`, `task_commands/progress.rs` `only_a_repeated_waiting_report_is_not_activity`, `engine/tests/e2e.rs` `a_question_waiting_for_its_answer_is_not_work_and_survives_a_memory_sleep`. Needs a runtime release for Intern/automation turns. |
| 2026-12-18 | `swarajbachu/wake-on-typing-and-sleeping-models` | Owner report: a cloud Intern's computer asleep showed a Sleeping row with Wake above the composer, and its model list said "Checking available agents…" forever (models come from the computer, which never loads while asleep). | Typing in the composer (real keyboard or IME input, never a restored draft) and opening the model list wake the computer. Send already held the message and woke it. The composer's Sleeping row is gone; only a failed wake shows, with Try again. A wake with no send is bounded by idle sleep (no turn, so nothing keeps it awake). The no-composer cloud window keeps its Wake button. |
| 2026-12-24 | found by reading, `swarajbachu/simple-messages-server` | The other way round: a computer could fall asleep under a person who only typed in its terminal or edited files. Their activity counted for the 60 seconds their connection ticket was valid, and the connection stays open for hours. | Activity on an open connection counts while the person still holds it (COST-24). |
| 2026-12-24 | staging, 12:01 and 12:05 | The provider refused to create a computer within 22 ms. It was filed as "outcome unknown", so the next try came after 4 min 16 s, and the person saw nothing the whole time. | A refusal of a create proves that nothing was made. It is asked again in seconds and ends with a plain reason (COST-25). The provider's words are logged, because "no room" and "too many requests" look alike without them. |
| 2026-12-26 | found while measuring database traffic | Since 14 December the computer time of free plans was not recorded at all: 428 reports were refused with `cloud_billing_policy_invalid` in every pass. Their allowance never filled, so nothing would have stopped a computer left running. Paying customers were not affected. | Computer time, phone time and model use each had their own copy of "who pays for this period", and only the one for model use knew free plans. One rule, `billing::payer`, serves all three: a free plan's use is recorded like any other and nothing is sent to a payment provider. |
| 2026-12-27 | `swarajbachu/quiet-connectors-and-archived-computers` | From 15:55Z no new cloud computer could start in production: the provider account was full (100 of 100, shared with staging). 39 of them belonged to chats archived up to 25 days earlier. Their backup had failed with `recovery_io_permissiondenied`: the runtime seals the agent CLIs it downloads (0555 directories), and the helper, unpacking its own archive to check it, cannot create files in a directory that is already read-only. A stopped backup was then never looked at again. Staging never saw it, because its recovery allow-list is empty. | The backup also held those CLIs, about 700 MB for an empty chat, and did not fit the 1 GB disk that verifies it. The server leaves them out and opens read-only directories before it launches a capture, so computers with any software are covered. A stopped backup is due again a day later (COST-27). |
| 2026-12-27 | `swarajbachu/antigravity-backups` | Five archived chats kept their computers although backups work again. | A chat with an Antigravity agent was refused a backup (`recovery_native_agent_unsupported`), because the agent's memory was not part of one. It is now: agy's `conversations` and `brain` folders, never the folder above them, which holds the Google sign-in (COST-28). The check runs in the server and on the computer, so a computer with older software is still refused and kept. |
| 2026-12-27 | `swarajbachu/stop-computers-that-cannot-sleep` | Staging (`workspace_d0231f1c`): a computer that had stopped answering stayed on for 2 h 25 min. Every sleep, the backstop's too, asked the provider to hibernate it, and the provider refused ("couldn't hibernate that machine") because nothing inside answered. | A plain sleep that is refused while the machine still runs stops it instead (0.4 s on that machine). Its disk stays, and a wake starts it (COST-30). |
| 2026-12-27 | `swarajbachu/replace-unresponsive-new-computer` | Staging, 19:22Z (`workspace_d0231f1c`): the provider handed out a new computer with 1 CPU. It was resized to its plan's size and then stopped answering uploads. The start asked the same computer again until the 10 min deadline, and the chat's first message was never delivered. 1 of 42 new computers that day. | A new computer that has not connected after 90 s is removed and the same start goes on with another one (COST-29). |
| 2026-12-29 | #1446 | Cloud ran on for people who had not paid for it. A refund changed nothing: the month stayed usable to its end. A subscription ended while its month was unpaid also became usable to that month's end. | A subscription that ends keeps only the time that was paid for (`Subscription::settled`), and a full refund of the current period ends it at the provider and here. Tests with a stand-in provider; a real test-mode payment on staging is pending. |
| 2026-12-30 | `swarajbachu/finished-threads-give-back-computers` | The provider account was close to full again: 88 of 100, shared with staging. 33 of the 48 in production had run an Intern's thread. All of them slept with nothing left to do, 24 of them for more than two days, and nothing would ever have deleted them. | An Intern starts a new thread for every piece of work, and only a person or the Intern archived one. The server does it now, two days after the thread's computer went to sleep for good (COST-32). |
| 2026-12-30 | `swarajbachu/backups-keep-outside-links` | An archived chat's backup failed on every try (`recovery_external_symlink`), each time waking its computer for 80 seconds, and the computer could never be given back. | One link that points out of its folder, as every Python environment has, refused the whole backup. Such a link is now kept as it is and never followed; the check on our server leaves links out (COST-33). |
| 2026-12-31 | `swarajbachu/smaller-cloud-storage` | Object storage held 274 GB for 247 production computers, although the text of all 502 conversations is 13 MB. | Two leaks. Every save of a transcript wrote a whole new copy and nothing removed the one before: 10.8 GB in 70,081 files, one chat 6,505 times. And a backup packed the whole computer, installed packages and build output included: 263 GB for 212 backups, up to 10 GB for one chat. A replaced copy is now deleted after the newer one is saved (COST-34), and an archived chat is backed up without what tools make again (COST-35). |
| 2027-01-02 | `swarajbachu/bill-deleted-chats` | Staging alerted most days that boxd ran hours longer than we metered: 6.7 h against 4.6 h on 2026-12-31, over 119 machines. | Every metered machine matched to the second; the whole gap was the 78 machines of chats deleted the day they ran. A day settles after it closes, and by then the deleted chat's row no longer named its machine, so its time was billed to nobody: a computer could run all day for free. Settlement now finds the chat through the machine ledger, which outlives it (COST-37). Deleting also erased when the computer slept, so the usage view went on counting a deleted chat as awake from its last settled day to its deletion, all month: 256 h on one production account. A deleted chat now keeps its last sleep and is estimated only until its last day has settled (COST-38). Production never alerted because its worker lacked `BOXD_BILLING_ENABLED` and `BOXD_BILLING_CUTOVER_AT`, which the drift check needs and only `api.env` had: both belong in `runtime.env`. |

## Root causes

1. **"Busy" was defined in many places, each a little differently.** The
   same set of states is spelled out in `idle.rs BUSY`, `idle_candidates.sql`,
   `idle_deadline.sql`, `awake.sql`, `keep_running.rs`, `facts.sql` and the
   runtime's `heartbeat_due`. Every incident so far was one of those lists
   counting a state that does no work: `outcome-unknown` (Nov 18),
   `uploading` with a failed job (Dec 2), `waiting-input` (Dec 16).
2. **Unbounded "in flight".** A row in a non-terminal phase was trusted
   forever, even after the job driving it had failed. That covers recovery
   rows, lifecycle ops in `launching`, and allocation retries past attempt 400.
3. **Only rows the DB calls awake get idle sleep.** Idle sleep and the
   backstop select `ready`/`setup`/`pausing`. A machine the DB records as
   `paused` or `archived` but that runs at the provider is visible only to
   reconciliation.
4. **The runtime's own reports keep the computer awake.** Heartbeats and
   reports count as activity. A runtime that keeps reporting a turn with no
   live run, or a question that is only waiting, holds idle sleep off by
   itself.
5. **"Asleep" was not one state.** Boxd standby is asleep to the app but
   billed for RAM. Every completion check counted it as done.
6. **Nobody looked.** Until #241 nothing compared provider truth with the
   DB, and until #512 nothing alerted on an owned machine awake with no
   recorded activity.

## Fixes that worked / fixes that didn't

Worked:
- **Defenses that don't depend on the cause.** The max-quiet-awake backstop
  (#240) and provider reconciliation (#241) caught classes the first fix
  never anticipated. They are the reason later incidents were hours and not
  weeks. They are only as good as their exceptions, though: every Dec 16
  layer exempted `waiting-input`.
- **A deadline on every in-progress state that ends in a visible failure**
  (#284 start, #368 stale lifecycle ops, #652 runtime start overdue, #528
  turn liveness, #240 quiesce timeout). Each one turned an "awake forever" into
  a 10 to 20 minute cost and a Retry button.
- **Stuck-state matrices** (`backstop/tests.rs`, `start_deadline_tests.rs`):
  one row per combination found in code. When a new state appears, add a row
  and the table shows the decision.
- **Bounding in-flight by job state** (#512), not by the row's own phase.

Didn't work, or only moved the problem:
- **Per-symptom patches to one predicate.** #240 fixed `outcome-unknown` in
  three SQL files. `waiting-input` sat in the same lists, plus three more,
  and shipped the same bug a month later. The Dec 16 fix also edits seven
  places. A single shared definition of "working" is still missing. The
  owner's rule for shared-root bugs applies: one redesign that owns the
  definition, not another patch to each copy.
- **Holding the computer awake for anything "pending"** (#979, closed). An
  unanswered call or question that keeps a machine awake is the same bug as
  Dec 16. Wake on the answer instead.
- **Tests that encoded the bug.** On main the backstop matrix asserts
  `waiting-input turn, runtime alive` is `Never` slept. The guard enforced
  the incident.
- **Trusting standby as asleep** until #696; and the 7-day archive retention
  (#226) that #738 had to cut to 1 day.
- **Deleted guards.** The December test cleanup removed the #512 regression
  test (`a_failed_backup_never_keeps_an_archived_computer_awake`), the #368
  side tests and the server-side turn liveness tests
  (`admission_batch/tests/turn_liveness.rs` is now only a comment). COST-05
  and COST-07 below restore two of them.

## Invariants

All PostgreSQL tests are `#[ignore]` and need `ZUSE_CLOUD_TEST_DATABASE_URL`
pointing at a localhost database. CI's `cloud.yml` sets it and runs
`--include-ignored`.

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| COST-01 | Once nothing has happened on an awake computer for `max_quiet_awake_ms`, it is admitted to sleep, through idle or the backstop; the only exceptions are a genuinely working turn and operations that own the machine (reported as `held`). | `crates/cloud/src/runtime/lifecycle/backstop/tests.rs` `regression_guard_no_computer_stays_awake_past_max_quiet` | TESTED |
| COST-02 | A turn waiting for the user's answer never keeps a computer awake: no busy predicate, no `live-turn` hold, no running-limit renewal, no reconciliation `activeTurn`, no heartbeat, no runtime activity beat. | `crates/cloud/src/runtime/lifecycle/idle/tests.rs` `waiting_for_an_answer_never_keeps_a_computer_awake` (static check over every busy query) and the waiting-input case in `idle_deadline_respects_recent_work_busy_states_scope_and_durable_pause` (PostgreSQL); `backstop/tests.rs` matrix rows `waiting-input turn, runtime alive` / `bound to a replaced runtime` = `Normal`; `task_commands/progress.rs` `only_a_repeated_waiting_report_is_not_activity`; `crates/engine/tests/e2e.rs` `a_question_waiting_for_its_answer_is_not_work_and_survives_a_memory_sleep` | ADDED (#1042) |
| COST-03 | `outcome-unknown` and every finished turn hold the computer for one idle window only. | `backstop/tests.rs` matrix rows `outcome-unknown turn`, `completed turn`; `idle/tests.rs` `idle_deadline_respects_recent_work_busy_states_scope_and_durable_pause` | TESTED |
| COST-04 | Live background work holds idle sleep only while it shows progress (30 min stall) and within its maximum (8 h). | `crates/cloud/src/runtime/lifecycle/idle/tests.rs` `background_work_holds_idle_sleep_within_its_bounds` | TESTED |
| COST-05 | A started turn earns a runtime heartbeat (a command write that holds idle sleep off) only while its run is alive; finished turns never beat. | `crates/cloud-runtime/src/task_progress.rs` `tests::a_started_turn_whose_run_is_gone_gets_no_heartbeat` | ADDED |
| COST-06 | The server fails a starting/running turn with no report for the liveness window as `stalled`; a late report cannot reopen it. | Engine half: `crates/engine/tests/turn_liveness.rs` `a_silent_turn_ends_as_stalled_under_the_cloud_fallback_window`. Server half MISSING: in `crates/cloud/src/runtime/admission_batch/tests/turn_liveness.rs`, admit a turn, report `running` once, call `stall_silent_turns_once(now + window + 1)`, assert state `failed`/`stalled`, and assert a later `running` report is refused. Catches #528's 17.8 h running turn. | MISSING |
| COST-07 | An archived or paused computer awake at the provider is slept by reconciliation unless an operation whose job is still pending/running holds it. | `crates/cloud/src/runtime/provider_reconciliation/tests.rs` `an_archived_computer_whose_backup_gave_up_is_slept` (DB); `an_awake_machine_the_database_records_asleep_is_slept` (pure) | ADDED |
| COST-08 | A ready computer quiet past the reconciliation bound is paused through the lifecycle; a machine not recorded in this environment is never touched; a resuming one is never slept. | `provider_reconciliation/tests.rs` `the_pass_classifies_against_the_database_and_acts_only_when_safe`, `a_machine_unknown_to_this_environment_is_never_touched`, `a_resuming_computer_is_never_slept_and_off_does_nothing` | TESTED |
| COST-09 | An owned machine awake with nothing recorded for 6 h raises `cost:awake-quiet`; a day with 22 h awake, hours of standby, or meter drift raises a daily alert. | `the_pass_classifies_against_the_database_and_acts_only_when_safe` (`cost:awake-quiet`), `the_cost_check_flags_hours_of_standby_alongside_running_findings`, `the_cost_check_alerts_on_standby_and_on_drift_from_our_meter`, `meter_drift_flags_unmetered_overmetered_and_total_gaps_only` | TESTED |
| COST-10 | In hibernate mode standby never counts as a finished sleep; a pause of a standby machine sends a fresh hibernate. | `crates/cloud/src/providers/boxd_tests.rs` `in_hibernate_mode_no_sleep_completes_in_standby`; `crates/cloud/src/runtime/lifecycle/worker/tests.rs` `a_pause_never_settles_on_standby_when_standby_does_not_finish_the_sleep`; `provider_reconciliation/tests.rs` `a_standby_machine_of_an_asleep_computer_is_hibernated_when_enabled` | TESTED |
| COST-11 | A guest that never answers quiescence still has its machine slept. | `lifecycle/worker/tests.rs` `unanswered_quiescence_still_sleeps_the_machine` | TESTED |
| COST-12 | Every in-progress start state has a deadline: a first start with no machine after 10 min stops visibly; an enrolled runtime that never comes online stops its machine. | `crates/cloud/src/runtime/allocation/start_deadline_tests.rs` `first_start_never_hangs_in_any_stuck_state`, `an_enrolled_runtime_that_never_comes_online_stops_its_machine_at_the_deadline` | TESTED |
| COST-13 | A lifecycle op left unfinished on a paused computer past its deadline is settled to sleep, and Archive then works. | `crates/cloud/src/runtime/lifecycle/stale/tests.rs` `a_resume_an_older_server_gave_up_on_is_settled_slept_and_archivable` | TESTED |
| COST-14 | Archiving schedules machine deletion after `ARCHIVE_RETENTION_MS` (1 day); unarchive cancels it. | `crates/cloud/src/runtime/recovery/archive_retention_tests.rs` `archive_schedules_machine_deletion_and_unarchive_cancels_it` | TESTED |
| COST-15 | A working turn has a maximum duration. Today a turn whose run keeps ticking (a hung tool call ticks every 15 s and the engine watchdog skips open tool calls) is `live-turn`, never slept, with only the 22 h daily alert. | MISSING spec: backstop matrix row `running turn, alive past the turn maximum` expecting `Backstop`, once a maximum exists (production change needed first, like `ZUSE_CLOUD_BACKGROUND_MAX_MS`). | MISSING |
| COST-16 | Reconciliation's `active_turn` exemption is time-bounded like every other in-flight clause. Today `ready` + `active_turn` is `in-use` forever. | MISSING spec: pure test in `provider_reconciliation/tests.rs`: `ready(NOW - 30 * HOUR)` with `active_turn: true` and `last_turn_at` 30 h old, assert `ShouldSleep`/`Pause` once a bound exists (needs a facts/classify change). | MISSING |
| COST-24 | What a person does on an open connection (typing in a terminal, editing files) keeps the computer awake however long ago the connection was opened. An open window nobody touches does not. | `crates/cloud/src/runtime/lifecycle/idle/tests.rs` `idle_deadline_respects_recent_work_busy_states_scope_and_durable_pause` (PostgreSQL) | ADDED |
| COST-25 | A provider that refuses to create a computer for now is asked again after 2 to 32 seconds, each time after a lookup by name, so there is never a second machine. Refused until the start's deadline, the start ends with a reason a person can read and a Retry that works. | `crates/cloud/src/runtime/allocation/start_deadline_tests.rs` `a_create_refused_for_now_is_asked_again_in_seconds_and_makes_one_machine`, `a_machine_that_is_there_after_a_refusal_is_adopted`, `a_create_refused_throughout_ends_with_a_reason_to_read` (PostgreSQL) | ADDED |
| COST-26 | A web chat out of sight does not keep its computer awake: the one just left lets go after 30 s, every other at once, and a chat shown again picks its computer up. | `apps/web-solid/e2e/hosted-chats.mjs` steps "only chats just looked at keep their computers awake" and "a chat left long enough picks its computer up again" | ADDED |
| COST-27 | A failed backup never keeps an archived computer for good: a capture leaves out the downloaded agent CLIs and opens read-only directories, and a backup that stopped starts over a day later until the computer is removed. | `crates/cloud/src/runtime/recovery/stages_tests.rs` `capture_leaves_agent_clis_out_and_opens_read_only_directories`, `crates/cloud/src/runtime/recovery/archive_retention_tests.rs` `a_computer_whose_backup_stopped_is_due_again`, `crates/cloud/tests/cases/recovery.rs` `a_stopped_backup_starts_over_and_its_computer_is_removed` (PostgreSQL) | ADDED |
| COST-27 | Computer time on a free plan is recorded and counts against its allowance, and nothing about it is sent to a payment provider. | `crates/cloud/src/billing/settlement/tests.rs` `boxd_reports_settle_periods_old_machines_manual_caps_and_atomic_retries` (PostgreSQL) | ADDED |
| COST-28 | An archived chat of every agent a cloud computer can run is backed up with that agent's memory and without its sign-in. | `recovery::tests::full_native_wal_round_trip_retains_history_journals_work_and_fresh_identity`, `recovery::files::login_exclusion_tests` (cloud runtime) | ADDED |
| COST-30 | A computer the provider can't hibernate is stopped, disk kept, once its runtime has shut down or is gone. A sleep that keeps memory never stops one. | `crates/cloud/src/providers/boxd_tests.rs` `a_machine_that_refuses_to_sleep_is_stopped` | ADDED |
| COST-29 | A new computer that never connects is replaced once per start: its boot grant is renewed first, the provider confirms it is gone, and only then is another one made, so there are never two. One whose runtime connected is never replaced. | `crates/cloud/src/runtime/allocation/start_deadline_tests.rs` `a_new_computer_that_never_connects_is_replaced_once`, `a_replacement_waits_until_the_old_computer_is_gone`, `a_computer_that_connected_is_never_replaced` (PostgreSQL) | ADDED |
| COST-31 | Cloud is usable only for time that was paid for: a full refund of the current period, or an end while the period is unpaid, ends it at once and for good. A partial refund, an earlier period's refund and a refunded plan change end nothing. | `crates/cloud/src/billing/payments/events/tests.rs` `signed_provider_delivery_preserves_subscriptions_periods_and_money` (PostgreSQL) | ADDED |
| COST-32 | An Intern's thread that has slept two days with nothing left to do gives its computer back: the server archives it, which backs it up and deletes the computer at once. Never while a message, a question, a report or an automation waits, and any use starts the two days over. Its Intern's next message brings it back; an archive by a person or the Intern stays. | `crates/cloud/src/runtime/admission_batch/tests/finished_threads.rs` `a_finished_thread_gives_its_computer_back_and_its_interns_message_returns_it` (PostgreSQL) | ADDED |
| COST-33 | A link that leaves its folder never stops a backup: it is stored and put back as a link, nothing behind it enters the backup, and the check on our server unpacks no links. | `recovery::tests::links_that_leave_their_folder_are_kept_and_never_followed` | Added |
| COST-34 | Object storage holds one copy of a chat's transcript: a few seconds after a newer save, the copy it replaced is deleted with its pages, so someone already opening that copy can finish or gets the newer one. A copy missed by a failed delete or a restart goes with its chat. | `crates/cloud/tests/postgres.rs` `encrypted_transcript_publication_and_archived_reads_preserve_original_contracts_without_compute` (PostgreSQL) | ADDED |
| COST-35 | An archived chat is backed up without installed packages, build output and caches. Committed files, files Git can't answer for, folders with a checkout of their own and folders like `build` or `dist` stay, and "Update computer" keeps everything. Leaving out never stops a backup: what isn't removed in 30 seconds is backed up. | `crates/cloud/src/runtime/recovery/stages_tests.rs` `an_archived_computer_is_backed_up_without_what_tools_make_again`; `crates/cloud/src/runtime/provider/tests.rs` (only the archived computer) | ADDED |
| COST-37 | A computer's time is billed to the account that used it, also when its chat is deleted before the day settles. | `billing::settlement::tests::boxd_reports_settle_periods_old_machines_manual_caps_and_atomic_retries` (`ws-deleted`) | ADDED |
| COST-38 | A deleted chat still isn't charged for time its computer ran while it should have slept, and its unsettled time leaves the usage view once the day it was deleted has had a day to settle. | `billing::plans::pg_tests::unsettled_machine_time_is_estimated_after_settled_time` (`ws-slept`, `ws-ran`), `permanent_delete_purges_archives_and_ciphertext_then_keeps_a_content_free_thirty_day_tombstone` (`asleepSince`) | ADDED |

## Before you touch idle sleep, reconciliation, turn states or provider sleep, read this

- [ ] Adding a turn, lifecycle, setup, backup or Intern state? Decide: is it
      *working* (needs the CPU now) or *waiting* (for a user, a job or a
      wake)? Only working holds a computer awake. Waiting sleeps and the event
      wakes it.
- [ ] Grep every busy list and change them together: `idle.rs` (`BUSY`),
      `idle_candidates.sql`, `idle_deadline.sql`, `awake.sql`,
      `keep_running.rs` (`BUSY_COMPUTERS`),
      `provider_reconciliation/facts.sql`, `reconciliation_pause.rs`,
      `cloud-runtime/src/task_progress.rs` (`heartbeat_due`,
      `any_live_run`). Missing one is how three incidents shipped.
- [ ] Add a row to the matrix in `lifecycle/backstop/tests.rs` for the new
      state. If its expectation is `Never`, write down why it can't run
      forever.
- [ ] Every non-terminal phase needs a deadline that ends in a visible
      failure (Retry/Delete) and a slept machine. A row is "in flight" only
      while the job driving it is pending/running and recently updated.
- [ ] Anything the runtime sends periodically (heartbeat, background report,
      activity post) counts as activity. Make sure it stops when the work
      stops.
- [ ] Touching provider sleep? Check `Provider::completes_sleep`. Asleep must
      mean "not billed for compute or RAM", not "not running".
- [ ] Reconciliation acts only on machines recorded in this environment.
      Staging and prod share one Boxd org.
- [ ] Run the cloud DB suite once before merge:
      `ZUSE_CLOUD_TEST_DATABASE_URL=postgres://...@127.0.0.1/... cargo test -p zuse-cloud -- --include-ignored`.
- [ ] After deploy, verify in real use: leave a chat quiet and check it
      sleeps after the idle window; ask a question, don't answer it, and check
      it sleeps; open Usage and look at awake hours per machine. Run the
      Boxd-wide running-vs-DB audit and treat archived+running as an
      incident.

## Related

- [command-sender-identity.md](command-sender-identity.md): a computer Slack started for a refused request stayed up (SENDER-4).
- [cloud-intern-parity.md](cloud-intern-parity.md): Intern calls and questions decide what counts as work.
- [base-runtime-rollouts.md](base-runtime-rollouts.md) and [updates.md](updates.md): update attempts and release changes hold or block sleep.
- [runtime-killed-by-agent-work.md](runtime-killed-by-agent-work.md): a killed runtime leaves turns live with no run.
- [reconnect.md](reconnect.md): wake and reconnect after sleep.
- [version-skew.md](version-skew.md): older runtimes report states the server must still bound.
- [verification-gaps.md](verification-gaps.md): API-only checks never left a chat quiet long enough to notice.
- [slack-delivery.md](slack-delivery.md), [startup-speed.md](startup-speed.md), [wrong-merge-base.md](wrong-merge-base.md).
- `internal-docs/cloud-standby-cost.md`: the standby investigation behind #695/#696.

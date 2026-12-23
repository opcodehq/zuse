//! The step function against every state it can be given, and against a
//! small computer that loses replies, crashes and falls silent.
//!
//! `every_case` crosses more than production can reach, on purpose: a rule
//! that holds for impossible states holds for the ones we did not think of.
use super::{
    deadlines::{self, backoff},
    policy::{Action, policy},
    record::*,
    step::{Because, Decision, step},
    *,
};
use zuse_protocol::computer_control::{Cause, Exit, Facts, Reply};

const NOW: Millis = 1_766_400_000_000;
const MINUTE: Millis = 60_000;
const OLD: Sha256 = Sha256::new([1; 32]);
const NEW: Sha256 = Sha256::new([2; 32]);

fn wanted() -> Vec<Desired> {
    let desired = |presence, awake_until, base: Option<&str>| Desired {
        presence,
        awake_until,
        base: base.map(str::to_owned),
        keep_until: 0,
    };
    vec![
        desired(Presence::Awake, NOW + MINUTE, None),
        desired(Presence::Awake, NOW + MINUTE, Some("base-2")),
        // Its idle time has come.
        desired(Presence::Awake, NOW, None),
        desired(Presence::Asleep, 0, None),
        desired(Presence::Archived, 0, None),
        desired(Presence::Deleted, 0, None),
    ]
}
fn machines() -> Vec<Option<Seen<Machine>>> {
    let mut all = vec![None];
    for value in [
        Machine::Absent,
        Machine::Starting,
        Machine::Running,
        Machine::Standby,
        Machine::Asleep,
    ] {
        for at in [NOW, NOW - deadlines::MACHINE_FRESH - 1] {
            all.push(Some(Seen { value, at }));
        }
    }
    all
}
fn runtimes() -> Vec<Option<Seen<Runtime>>> {
    let mut all = vec![None];
    for value in [
        Runtime::NotStarted,
        Runtime::Starting,
        Runtime::Serving,
        Runtime::Parked,
        Runtime::Unreachable,
        Runtime::Exited {
            exit: Exit::default(),
            starts: 1,
            local_proof: false,
        },
    ] {
        for at in [NOW, NOW - deadlines::RUNTIME_SILENT] {
            all.push(Some(Seen {
                value: value.clone(),
                at,
            }));
        }
    }
    all
}
fn versions() -> Vec<Version> {
    let base = Version {
        base: Some("base-1".into()),
        installed: Some(OLD),
        proven: Some(OLD),
        ..Version::default()
    };
    vec![
        Version::default(),
        base.clone(),
        // An update is ready.
        Version {
            staged: Some(NEW),
            target: Some(NEW),
            ..base.clone()
        },
        // It was just installed and has proved nothing.
        Version {
            installed: Some(NEW),
            previous: Some(OLD),
            target: Some(NEW),
            ..base
        },
    ]
}
fn failures() -> Vec<Option<Failure>> {
    let mut all = vec![None];
    for cause in Cause::ALL {
        for (count, age, repaired, given_up) in [
            (1, 0, false, false),
            (1, MINUTE, false, false),
            (4, 5 * MINUTE, false, false),
            (4, 5 * MINUTE, true, false),
            (9, 60 * MINUTE, false, false),
            (4, 5 * MINUTE, false, true),
        ] {
            all.push(Some(Failure {
                cause,
                count,
                first_at: NOW - age,
                at: NOW - age,
                repaired,
                given_up,
            }));
        }
    }
    all
}
fn steps_in_progress() -> Vec<Option<InProgress>> {
    let mut all = vec![None];
    for kind in [
        StepKind::Create,
        StepKind::Wake,
        StepKind::Start,
        StepKind::Quiesce,
        StepKind::Sleep,
        StepKind::PrepareLauncher,
        StepKind::Swap,
        StepKind::Restore,
        StepKind::Repair,
        StepKind::Capture,
        StepKind::Remove,
    ] {
        for effect in [Effect::Unknown, Effect::Accepted] {
            for age in [1, deadlines::deadline(kind)] {
                all.push(Some(InProgress {
                    id: "step".into(),
                    kind,
                    version: Some(NEW),
                    effect,
                    started_at: NOW - age,
                    deadline_at: NOW - age + deadlines::deadline(kind),
                }));
            }
        }
    }
    all
}

/// Calls `check` with every combination: first every failure with no step in
/// progress, then every step in progress with none and with one failure.
fn every_case(mut check: impl FnMut(&Desired, &Observed, Decision)) {
    let failures = failures();
    let one_failure = [None, failures[1]];
    let mut cases = 0u64;
    let mut run = |steps: &[Option<InProgress>], failures: &[Option<Failure>]| {
        let mut o = Observed::default();
        for desired in wanted() {
            for machine in machines() {
                o.machine = machine;
                for runtime in runtimes() {
                    o.runtime = runtime;
                    for version in versions() {
                        o.version = version;
                        for storage in [Storage::NotEnrolled, Storage::Enrolled, Storage::Captured]
                        {
                            o.storage = storage;
                            for (swap_safe, launcher_proven, maybe_working) in [
                                (SwapSafety::Safe, true, false),
                                (SwapSafety::Safe, false, false),
                                (SwapSafety::Busy, true, false),
                                (SwapSafety::Unknown, true, true),
                            ] {
                                o.swap_safe = swap_safe;
                                o.maybe_working = maybe_working;
                                o.guest.launcher_proven = launcher_proven;
                                for unmet in [None, Some(NOW - 11 * MINUTE)] {
                                    o.unmet_since = unmet;
                                    for step_now in steps {
                                        o.in_progress.clone_from(step_now);
                                        for failure in failures {
                                            o.failure = *failure;
                                            cases += 1;
                                            check(&desired, &o, step(&desired, &o, NOW));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    };
    run(&[None], &failures);
    run(&steps_in_progress(), &one_failure);
    assert!(cases > 1_000_000, "only {cases} cases");
}

#[test]
fn every_state_gets_a_decision_and_a_time_to_look_again() {
    every_case(|desired, o, decision| {
        match &decision.step {
            Some(_) => assert!(decision.check_at > NOW, "{desired:?} {o:?}"),
            // Only recording a step's end is due at once.
            None if matches!(decision.because, Because::StepOver(_)) => {
                assert!(o.in_progress.is_some());
                assert_eq!(decision.check_at, NOW);
            }
            None => assert!(decision.check_at > NOW, "{desired:?} {o:?}"),
        }
        assert!(
            decision.check_at <= NOW + deadlines::REST_RECHECK.max(3 * 60 * MINUTE),
            "{desired:?} {o:?} is not looked at again until {}",
            decision.check_at
        );
    });
}

#[test]
fn only_a_binary_that_cannot_run_or_prove_itself_is_replaced_by_the_previous_one() {
    let mut restored = std::collections::HashSet::new();
    every_case(|_, o, decision| {
        if let Some(Step::Restore { to }) = decision.step {
            let cause = o.failure.expect("a restore needs a failure").cause;
            assert_ne!(cause, Cause::Unrecognized);
            assert!(
                matches!(cause, Cause::BinaryCannotStart | Cause::HealthProofFailed),
                "{cause:?}"
            );
            assert_eq!(Some(to), o.version.previous);
            assert_ne!(Some(to), o.version.installed);
            restored.insert(cause);
        }
    });
    // The rule is not kept by never restoring.
    assert_eq!(restored.len(), 2);
    for cause in Cause::ALL {
        let row = policy(cause);
        assert_eq!(
            row.action == Action::Restore || row.then == Action::Restore,
            matches!(cause, Cause::BinaryCannotStart | Cause::HealthProofFailed),
            "{cause:?}"
        );
    }
}

#[test]
fn giving_up_never_leaves_a_machine_running() {
    let mut gave_up = 0;
    every_case(|desired, o, decision| {
        if let Some(Step::GiveUp { .. }) = decision.step {
            gave_up += 1;
            assert!(
                matches!(
                    o.machine.map(|seen| seen.value),
                    Some(Machine::Asleep | Machine::Absent)
                ),
                "{desired:?} {o:?}"
            );
        }
        // And one that gave up with its machine on is on its way to sleep.
        if o.failure.is_some_and(|f| f.given_up)
            && o.in_progress.is_none()
            && desired.presence != Presence::Deleted
            && let Some(step) = &decision.step
        {
            assert!(
                matches!(
                    step,
                    Step::Look(_) | Step::Quiesce { .. } | Step::Sleep { .. }
                ),
                "{step:?}"
            );
        }
    });
    assert!(gave_up > 0);
}

#[test]
fn an_update_waits_for_a_serving_computer_and_a_safe_moment() {
    let mut swapped = 0;
    every_case(|desired, o, decision| {
        let Some(update @ (Step::Swap { .. } | Step::PrepareLauncher)) = decision.step else {
            return;
        };
        swapped += 1;
        assert!(o.wanted_awake(desired, NOW));
        assert_eq!(o.machine.map(|seen| seen.value), Some(Machine::Running));
        assert_eq!(
            o.runtime,
            Some(Seen {
                value: Runtime::Serving,
                at: NOW
            })
        );
        assert_eq!(o.swap_safe, SwapSafety::Safe);
        if let Step::Swap { to, order } = update {
            assert!(o.guest.launcher_proven);
            assert_eq!((Some(to), Some(to)), (o.version.staged, o.version.target));
            assert_eq!(order.previous, o.version.installed.unwrap().to_string());
        }
    });
    assert!(swapped > 0);
}

#[test]
fn sleep_and_a_swap_are_never_in_progress_together() {
    every_case(|desired, o, decision| {
        let (Some(running), Some(next)) = (&o.in_progress, &decision.step) else {
            return;
        };
        if o.finished(running) {
            return;
        }
        if running.kind == StepKind::Swap && desired.presence != Presence::Deleted {
            assert!(matches!(next, Step::Look(_)), "{next:?} during a swap");
        }
        if matches!(running.kind, StepKind::Sleep | StepKind::Quiesce) {
            assert!(!matches!(next, Step::Swap { .. }), "a swap during a sleep");
        }
    });
}

#[test]
fn nothing_is_done_on_top_of_a_provider_call_with_an_unknown_outcome() {
    every_case(|_, o, decision| {
        let Some(running) = &o.in_progress else {
            return;
        };
        let provider = matches!(
            running.kind,
            StepKind::Create | StepKind::Wake | StepKind::Sleep | StepKind::Remove
        );
        if provider && running.effect == Effect::Unknown && !o.finished(running) {
            assert!(matches!(decision.step, None | Some(Step::Look(_))));
        }
    });
}

#[test]
fn a_deleted_computer_is_only_looked_at_and_removed() {
    every_case(|desired, _, decision| {
        if desired.presence == Presence::Deleted {
            assert!(matches!(
                decision.step,
                None | Some(Step::Look(_) | Step::Remove)
            ));
        }
    });
}

#[test]
fn a_machine_with_work_that_is_not_captured_is_only_removed_by_delete() {
    every_case(|desired, o, decision| {
        if decision.step == Some(Step::Remove) && desired.presence != Presence::Deleted {
            assert_ne!(o.storage, Storage::Enrolled, "{desired:?} {o:?}");
            assert!(!o.maybe_working, "{desired:?} {o:?}");
        }
        if let Some(Step::Create { from }) = decision.step {
            // A computer with work never comes back empty.
            assert_eq!(from == Source::Archive, o.storage == Storage::Captured);
            assert_ne!(o.storage, Storage::Enrolled);
            assert!(!o.maybe_working);
        }
    });
}

// ------------------------------------------------------------- incidents

/// A record and the steps taken on it, as the driver would take them.
struct Story {
    record: Record,
    now: Millis,
    ids: u32,
}
impl Story {
    /// A computer asleep with its memory kept, running a version that was
    /// just installed and still has the previous one beside it.
    fn asleep_after_an_update() -> Self {
        let mut record = Record {
            generation: 1,
            desired: Desired {
                presence: Presence::Asleep,
                awake_until: 0,
                base: None,
                keep_until: 0,
            },
            observed: Observed {
                storage: Storage::Enrolled,
                version: Version {
                    installed: Some(NEW),
                    previous: Some(OLD),
                    ..Version::default()
                },
                guest: GuestAbility {
                    launcher_proven: true,
                    memory_sleep: true,
                },
                ..Observed::default()
            },
        };
        for seen in [
            Sighting::Runtime {
                runtime: Runtime::Parked,
                version: Some(NEW),
            },
            Sighting::Machine(Machine::Asleep),
        ] {
            record.saw(
                Fact {
                    generation: 1,
                    seen,
                },
                NOW,
            );
        }
        assert!(record.intend(
            &Intent::NeedAwake {
                reason: AwakeReason::Message
            },
            NOW
        ));
        Self {
            record,
            now: NOW,
            ids: 0,
        }
    }
    fn saw(&mut self, seen: Sighting) {
        self.record.saw(
            Fact {
                generation: 1,
                seen,
            },
            self.now,
        );
    }
    /// Decides and starts the step, or records the end of the current one.
    fn next(&mut self) -> Decision {
        let decision = step(&self.record.desired, &self.record.observed, self.now);
        if let Because::StepOver(cause) = decision.because {
            self.record.failed(cause, self.now);
        }
        if let Some(step) = &decision.step {
            self.ids += 1;
            self.record.begin(self.ids.to_string(), step, self.now);
        }
        decision
    }
    /// The step in progress was refused with a supervisor's code.
    fn refused(&mut self, code: &str) {
        let id = self
            .record
            .observed
            .in_progress
            .as_ref()
            .unwrap()
            .id
            .clone();
        let cause = cause::of_code(code);
        self.saw(Sighting::StepFailed { id, cause });
    }
    /// Decides until a step other than a look comes, moving the clock.
    fn until_a_step(&mut self, runtime: &Runtime) -> Step {
        for _ in 0..100 {
            let decision = self.next();
            match decision.step {
                Some(Step::Look(Subject::Guest)) => {
                    self.now += 1;
                    self.saw(Sighting::Runtime {
                        runtime: runtime.clone(),
                        version: None,
                    });
                }
                Some(Step::Look(Subject::Machine)) => {
                    self.now += 1;
                    self.saw(Sighting::Machine(Machine::Running));
                }
                Some(step) => return step,
                None => self.now = decision.check_at.max(self.now + 1),
            }
        }
        panic!("no step: {:?}", self.record);
    }
}

/// 2026-12-21 and 22, ZUSE-302: a resume delivered again while the runtime
/// was still handling the first one was refused, and the server answered by
/// putting the previous version back, twice in production.
#[test]
fn a_resume_delivered_again_during_the_first_wake_never_touches_the_binary() {
    let mut story = Story::asleep_after_an_update();
    assert_eq!(story.next().step, Some(Step::Wake));
    story.saw(Sighting::Machine(Machine::Running));
    let started = Step::Start {
        version: Some(NEW),
        new_grant: false,
    };
    assert_eq!(story.next().step, Some(started.clone()));
    // Refused again and again, until just before it is hopeless.
    while story.now < NOW + 8 * MINUTE {
        story.refused("runtime_supervisor_resume_unconfirmed");
        assert_eq!(
            story.record.observed.failure.unwrap().cause,
            Cause::ResumeUnconfirmed
        );
        // The guest says it is still parked: the same start again.
        assert_eq!(story.until_a_step(&Runtime::Parked), started);
    }
    // The first wake completes, and nothing is held against the version.
    story.saw(Sighting::Runtime {
        runtime: Runtime::Serving,
        version: Some(NEW),
    });
    assert_eq!(story.next().because, Because::Met);
    let o = &story.record.observed;
    assert_eq!((o.failure, o.version.installed), (None, Some(NEW)));
    assert!(o.proven_here());

    // And if it never completes: asleep, with the reason and the binary.
    let mut story = Story::asleep_after_an_update();
    story.next();
    story.saw(Sighting::Machine(Machine::Running));
    story.next();
    loop {
        story.refused("runtime_supervisor_resume_unconfirmed");
        match story.until_a_step(&Runtime::Parked) {
            Step::Start { version, .. } => assert_eq!(version, Some(NEW)),
            other => {
                assert_eq!(other, Step::Sleep { memory: false });
                break;
            }
        }
    }
    story.now += 1;
    story.saw(Sighting::Machine(Machine::Asleep));
    assert_eq!(
        story.next().step,
        Some(Step::GiveUp {
            cause: Cause::ResumeUnconfirmed
        })
    );
    assert_eq!(story.record.observed.version.installed, Some(NEW));
    assert_eq!(story.next().because, Because::Met);
}

/// The kernel killed a new version for memory before it proved itself. That
/// says nothing about the version.
#[test]
fn an_out_of_memory_kill_during_probation_starts_the_same_version_again() {
    let mut story = Story::asleep_after_an_update();
    story.next();
    story.saw(Sighting::Machine(Machine::Running));
    story.next();
    let killed = |starts| Runtime::Exited {
        exit: Exit {
            signal: Some(9),
            out_of_memory: Some(true),
            ..Exit::default()
        },
        starts,
        local_proof: false,
    };
    for starts in 1..=2 {
        story.now += 1_000;
        story.saw(Sighting::Runtime {
            runtime: killed(starts),
            version: Some(NEW),
        });
        let failure = story.record.observed.failure.unwrap();
        assert_eq!((failure.cause, failure.count), (Cause::OutOfMemory, starts));
        // Looking at the same exit again is not another failure.
        story.saw(Sighting::Runtime {
            runtime: killed(starts),
            version: Some(NEW),
        });
        assert_eq!(story.record.observed.failure.unwrap().count, starts);
        assert_eq!(
            story.until_a_step(&killed(starts)),
            Step::Start {
                version: Some(NEW),
                new_grant: false
            }
        );
    }
    // The third time it stops, asleep, and says why.
    story.saw(Sighting::Runtime {
        runtime: killed(3),
        version: Some(NEW),
    });
    assert_eq!(
        story.until_a_step(&killed(3)),
        Step::Sleep { memory: false }
    );
    story.now += 1;
    story.saw(Sighting::Machine(Machine::Asleep));
    assert_eq!(
        story.next().step,
        Some(Step::GiveUp {
            cause: Cause::OutOfMemory
        })
    );
}

/// Serving in between does not start the count anew; ten minutes do.
#[test]
fn kills_for_lack_of_memory_count_within_ten_minutes_only() {
    for (apart, stops) in [(3 * 60_000, true), (6 * 60_000, false)] {
        let mut story = Story::asleep_after_an_update();
        story.next();
        story.saw(Sighting::Machine(Machine::Running));
        let mut given_up = false;
        for starts in 1..=6 {
            story.now += apart;
            story.saw(Sighting::Runtime {
                runtime: Runtime::Serving,
                version: Some(NEW),
            });
            assert!(
                !story
                    .next()
                    .step
                    .is_some_and(|s| s.kind() == StepKind::Start)
            );
            story.saw(Sighting::Runtime {
                runtime: Runtime::Exited {
                    exit: Exit {
                        signal: Some(9),
                        out_of_memory: Some(true),
                        ..Exit::default()
                    },
                    starts,
                    local_proof: true,
                },
                version: Some(NEW),
            });
            given_up |= story.record.observed.failure.unwrap().count >= 3;
        }
        assert_eq!(given_up, stops, "{apart} ms apart");
    }
}

/// 2026-11-24: a computer updated in place could not cold start, because
/// its launcher refused the new version.
#[test]
fn a_version_the_launcher_refuses_is_replaced_once_and_then_started() {
    let mut story = Story::asleep_after_an_update();
    story.record.observed.version.proven = Some(NEW);
    story.next();
    story.saw(Sighting::Machine(Machine::Running));
    story.next();
    story.refused("launcher_harness_release_refused");
    assert_eq!(
        story.until_a_step(&Runtime::NotStarted),
        Step::Restore { to: OLD }
    );
    story.saw(Sighting::Installed {
        installed: OLD,
        previous: None,
    });
    assert_eq!(story.record.observed.failure, None);
    assert_eq!(
        story.until_a_step(&Runtime::NotStarted),
        Step::Start {
            version: Some(OLD),
            new_grant: false
        }
    );
    // The restored one is refused too: there is nothing left to restore.
    story.refused("launcher_harness_release_refused");
    assert_eq!(
        story.until_a_step(&Runtime::NotStarted),
        Step::Sleep { memory: false }
    );
}

#[test]
fn a_message_while_the_computer_goes_to_sleep_wakes_it_afterwards() {
    let mut story = Story::asleep_after_an_update();
    story.saw(Sighting::Runtime {
        runtime: Runtime::Serving,
        version: Some(NEW),
    });
    assert!(story.record.intend(
        &Intent::WantAsleep {
            reason: AsleepReason::User
        },
        story.now
    ));
    assert_eq!(story.next().step, Some(Step::Quiesce { full: false }));
    assert!(story.record.intend(
        &Intent::NeedAwake {
            reason: AwakeReason::Message
        },
        story.now
    ));
    // The quiesce ends first; then the wish is simply still there.
    assert_eq!(story.next().because, Because::Waiting(StepKind::Quiesce));
    story.now += 1;
    story.saw(Sighting::Runtime {
        runtime: Runtime::Parked,
        version: Some(NEW),
    });
    assert!(matches!(story.next().step, Some(Step::Start { .. })));
}

#[test]
fn an_outage_of_ours_does_not_put_a_working_computer_to_sleep() {
    let mut story = Story::asleep_after_an_update();
    story.saw(Sighting::Runtime {
        runtime: Runtime::Serving,
        version: Some(NEW),
    });
    story.record.desired.awake_until = NOW + 600 * MINUTE;
    let lost = story.now;
    while story.now < lost + 59 * MINUTE {
        story.saw(Sighting::Runtime {
            runtime: Runtime::Unreachable,
            version: None,
        });
        let decision = story.next();
        assert!(matches!(decision.step, None | Some(Step::Look(_))));
        story.now = decision.check_at;
    }
    // But not for ever.
    story.now = lost + 61 * MINUTE;
    story.saw(Sighting::Runtime {
        runtime: Runtime::Unreachable,
        version: None,
    });
    assert_eq!(story.next().step, Some(Step::Sleep { memory: false }));
}

/// Found by the simulation (seed 8): a capture may take longer than the hour
/// a new wish holds. The wish ran out as if the computer were idle, and the
/// message that asked for it was dropped without a word.
#[test]
fn a_wish_does_not_run_out_while_the_computer_is_being_rebuilt() {
    let mut story = Story::asleep_after_an_update();
    story.record.observed.version.base = Some("base-1".into());
    story.saw(Sighting::Runtime {
        runtime: Runtime::NotStarted,
        version: Some(NEW),
    });
    story.saw(Sighting::Machine(Machine::Asleep));
    assert!(story.record.intend(
        &Intent::WantBase {
            release: "base-2".into()
        },
        NOW
    ));
    assert_eq!(story.next().step, Some(Step::Capture));
    // The capture takes two hours.
    story.now += 120 * MINUTE;
    assert!(story.now > story.record.desired.awake_until);
    let decision = story.next();
    assert_eq!(decision.because, Because::Waiting(StepKind::Capture));
    assert_eq!(decision.step, Some(Step::Look(Subject::Records)));
    story.saw(Sighting::Storage(Storage::Captured));
    story.saw(Sighting::Machine(Machine::Asleep));
    assert_eq!(story.next().step, Some(Step::Remove));
    story.now += 1;
    story.saw(Sighting::Machine(Machine::Absent));
    assert_eq!(
        story.next().step,
        Some(Step::Create {
            from: Source::Archive
        })
    );
    story.now += 1;
    story.saw(Sighting::Machine(Machine::Running));
    story.now += 1;
    story.saw(Sighting::Runtime {
        runtime: Runtime::Serving,
        version: None,
    });
    // It serves, and is not put to sleep for the time the capture took.
    assert_eq!(story.next().because, Because::Met);
    assert!(story.record.desired.awake_until >= story.now + deadlines::AWAKE_GRACE);

    // A wish that cannot be met ends too, with a reason.
    let mut story = Story::asleep_after_an_update();
    story.record.observed.version.base = Some("base-1".into());
    assert!(story.record.intend(
        &Intent::WantBase {
            release: "base-2".into()
        },
        NOW
    ));
    story.now += deadlines::REBUILT_WITHIN;
    assert_eq!(story.next().step, Some(Step::Look(Subject::Machine)));
    story.saw(Sighting::Machine(Machine::Asleep));
    assert!(matches!(story.next().step, Some(Step::GiveUp { .. })));
}

/// Found by the simulation: the answer to a start was lost, so the record
/// still said that everything was in the archive, and the machine that had
/// worked since was removed.
#[test]
fn a_machine_whose_start_was_never_answered_is_not_removed_unasked() {
    let mut story = Story::asleep_after_an_update();
    story.saw(Sighting::Storage(Storage::Captured));
    story.next();
    story.saw(Sighting::Machine(Machine::Running));
    story.now += 1;
    story.saw(Sighting::Runtime {
        runtime: Runtime::NotStarted,
        version: None,
    });
    assert!(matches!(story.next().step, Some(Step::Start { .. })));
    // No answer, and the chat is archived.
    assert!(story.record.intend(&Intent::WantArchived, story.now));
    let after = story.until_a_step(&Runtime::NotStarted);
    assert_eq!(after, Step::Sleep { memory: false });
    story.now += 1;
    story.saw(Sighting::Machine(Machine::Asleep));
    story.now += MINUTE;
    story.saw(Sighting::Machine(Machine::Asleep));
    assert_eq!(story.next().step, Some(Step::Look(Subject::Records)));
    // Our records know of the work: it is captured before anything else.
    story.saw(Sighting::Storage(Storage::Enrolled));
    assert_eq!(story.next().step, Some(Step::Capture));
}

/// Found by the simulation (seed 1523): the answer to a create arrived long
/// after its deadline. The controller judged by what it had seen before the
/// create, gave up, and left a new machine running that nobody knew of.
#[test]
fn a_machine_step_that_is_overdue_is_looked_at_before_it_is_judged() {
    let mut story = Story::asleep_after_an_update();
    story.record.observed.storage = Storage::Captured;
    story.saw(Sighting::Machine(Machine::Absent));
    assert!(story.record.intend(
        &Intent::NeedAwake {
            reason: AwakeReason::Message
        },
        story.now
    ));
    assert!(matches!(story.next().step, Some(Step::Create { .. })));
    let id = story.ids.to_string();
    story.now += 40 * MINUTE;
    story.saw(Sighting::StepAccepted { id });
    assert_eq!(story.next().step, Some(Step::Look(Subject::Machine)));
    story.saw(Sighting::Machine(Machine::Running));
    let next = story.next();
    assert!(!matches!(next.step, Some(Step::GiveUp { .. })), "{next:?}");
}

/// Found by the simulation (seed 1909): the provider had lost the machine,
/// and the controller asked for its sleep every five minutes for ever.
#[test]
fn a_machine_that_is_gone_is_not_put_to_sleep_again_and_again() {
    let mut story = Story::asleep_after_an_update();
    story.saw(Sighting::Runtime {
        runtime: Runtime::NotStarted,
        version: Some(NEW),
    });
    let reason = AsleepReason::User;
    assert!(
        story
            .record
            .intend(&Intent::WantAsleep { reason }, story.now)
    );
    assert_eq!(story.next().step, Some(Step::Sleep { memory: false }));
    let id = story.ids.to_string();
    story.saw(Sighting::StepFailed {
        id,
        cause: Cause::MachineMissing,
    });
    assert_eq!(story.next().step, Some(Step::Look(Subject::Machine)));
    story.saw(Sighting::Machine(Machine::Absent));
    assert_eq!(story.next().because, Because::Met);
}

/// Found by the simulation (seed 9033): an update failed, the supervisor put
/// the working version back, and the news arrived when the runtime could not
/// reach us. The controller replaced the working version by the one before it.
#[test]
fn a_failed_swap_says_nothing_about_the_version_that_was_put_back() {
    let mut story = Story::asleep_after_an_update();
    let swap = Step::Swap {
        to: NEWER,
        order: standing_order(NEW.to_string()),
    };
    story.record.begin("swap".into(), &swap, story.now);
    story.now += 1;
    story.saw(Sighting::Runtime {
        runtime: Runtime::Unreachable,
        version: Some(NEW),
    });
    story.saw(Sighting::StepFailed {
        id: "swap".into(),
        cause: Cause::BinaryCannotStart,
    });
    assert_eq!(story.record.observed.failure, None);
    assert_eq!(story.record.observed.in_progress, None);
    assert!(!matches!(story.next().step, Some(Step::Restore { .. })));
}

/// Found by the simulation (seed 71644): the machine was gone, the report of
/// its capture had been lost, and the controller gave up beside the archive.
#[test]
fn a_lost_machine_is_rebuilt_from_an_archive_we_had_not_heard_of() {
    let mut story = Story::asleep_after_an_update();
    story.saw(Sighting::Machine(Machine::Absent));
    assert_eq!(story.next().step, Some(Step::Look(Subject::Records)));
    story.saw(Sighting::Storage(Storage::Captured));
    let from = Source::Archive;
    assert_eq!(story.next().step, Some(Step::Create { from }));

    // Without an archive it says so.
    let mut story = Story::asleep_after_an_update();
    story.saw(Sighting::Machine(Machine::Absent));
    story.saw(Sighting::Storage(Storage::Enrolled));
    let cause = Cause::MachineMissing;
    assert_eq!(story.next().step, Some(Step::GiveUp { cause }));
}

/// Found by the simulation (seed 933): deleted while its machine was being
/// created. The older look said that there was none, and the new machine was
/// left running.
#[test]
fn a_delete_during_a_create_removes_the_machine_that_comes_out_of_it() {
    let mut story = Story::asleep_after_an_update();
    story.record.observed.storage = Storage::Captured;
    story.saw(Sighting::Machine(Machine::Absent));
    story.now += 1;
    let reason = AwakeReason::Message;
    assert!(
        story
            .record
            .intend(&Intent::NeedAwake { reason }, story.now)
    );
    assert!(matches!(story.next().step, Some(Step::Create { .. })));
    let id = story.ids.to_string();
    story.now += 1;
    story.saw(Sighting::StepAccepted { id });
    assert!(story.record.intend(&Intent::WantDeleted, story.now));
    assert_eq!(story.next().step, Some(Step::Look(Subject::Machine)));
    story.saw(Sighting::Machine(Machine::Running));
    assert_eq!(story.next().step, Some(Step::Remove));
}

/// Found by the simulation (seed 146): the computer could not be woken, and
/// the wish to archive it afterwards was taken for met. Its files were never
/// backed up and its machine never removed.
#[test]
fn a_computer_that_could_not_be_woken_can_still_be_archived() {
    let mut story = Story::asleep_after_an_update();
    story.saw(Sighting::Runtime {
        runtime: Runtime::NotStarted,
        version: Some(NEW),
    });
    story.saw(Sighting::Machine(Machine::Asleep));
    story.record.begin(
        "gave-up".into(),
        &Step::GiveUp {
            cause: Cause::ProviderUnavailable,
        },
        story.now,
    );
    assert_eq!(story.next().because, Because::Met);
    assert!(story.record.intend(&Intent::WantArchived, story.now));
    assert_eq!(story.next().step, Some(Step::Capture));
}

// ------------------------------------------------------------ classifier

#[test]
fn every_shared_example_has_the_cause_it_names() {
    let directory = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../protocol/fixtures/computer-control/v1"
    );
    let mut read = 0;
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let fixture: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let frame = fixture["frame"].clone();
        let cause = match fixture["kind"].as_str().unwrap() {
            "facts" => cause::of_facts(&serde_json::from_value::<Facts>(frame).unwrap()),
            "reply" => cause::of_reply(&serde_json::from_value::<Reply>(frame).unwrap()),
            _ => continue,
        };
        read += 1;
        assert_eq!(
            serde_json::to_value(cause).unwrap(),
            fixture["cause"],
            "{}",
            path.display()
        );
    }
    assert!(read >= 15, "only {read} examples with a cause");
}

/// Both paths exist until phase 6. They must agree on what proves that a
/// binary cannot start.
#[test]
fn the_older_launch_path_restores_for_the_same_codes() {
    for code in [
        "launcher_harness_release_refused",
        "launcher_exit_126",
        "launcher_exit_127",
        "launcher_exit_1",
        "launcher_exit_137",
        "launcher_runtime_hash_mismatch",
        "runtime_supervisor_resume_unconfirmed",
        "runtime_supervisor_fenced",
        "runtime_supervisor_repair_in_progress",
        "a_code_from_the_future",
    ] {
        assert_eq!(
            cause::of_code(code) == Cause::BinaryCannotStart,
            crate::runtime::rollback_eligible(code),
            "{code}"
        );
    }
}

#[test]
fn no_provider_error_and_no_timeout_says_anything_about_a_binary() {
    use crate::providers::ProviderError::*;
    let errors = [
        NotFound,
        Rejected,
        Conflict,
        RateLimited,
        Unavailable,
        OutcomeUnknown,
        InvalidResponse,
    ];
    let timeouts = steps_in_progress();
    for cause in errors
        .iter()
        .map(cause::of_provider)
        .chain(timeouts.iter().flatten().map(|s| cause::of_timeout(s.kind)))
    {
        assert_ne!(policy(cause).action, Action::Restore, "{cause:?}");
    }
}

// ------------------------------------------------------------ simulation

/// A small deterministic random source; a failing seed is in the message.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) % sides
    }
    fn one_in(&mut self, sides: u64) -> bool {
        self.roll(sides) == 0
    }
}

/// What is wrong with a version, if anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// It does not run on this machine at all.
    CannotRun,
    /// It starts and ends before its proof, each time.
    EndsEarly,
    /// It works after the swap, and the launcher refuses its next cold start
    /// (2026-11-24).
    RefusedLater,
}
const NEWER: Sha256 = Sha256::new([3; 32]);

/// What is really there, as opposed to what the record believes.
struct World {
    machine: Machine,
    runtime: Runtime,
    storage: Storage,
    starts: u32,
    installed: Sha256,
    previous: Option<Sha256>,
    /// The release the server wants here.
    target: Option<Sha256>,
    faults: [(Sha256, Option<Fault>); 3],
    launcher_proven: bool,
    /// The provider lost the machine, and with it work in no archive.
    lost: bool,
    /// How many machines there were: a call names the one it is for.
    machines: u32,
    /// The supervisor serves another identity, until it is repaired.
    fenced: bool,
}
impl World {
    fn fault(&self, version: Sha256) -> Option<Fault> {
        self.faults.iter().find(|(v, _)| *v == version)?.1
    }
    fn power_off(&mut self, machine: Machine) {
        self.machine = machine;
        if self.runtime != Runtime::Parked || machine == Machine::Absent {
            self.runtime = Runtime::NotStarted;
        }
        self.starts = 0;
    }
    fn killed(&mut self, dice: &mut Dice) {
        self.runtime = Runtime::Exited {
            exit: Exit {
                signal: Some(9),
                out_of_memory: dice.one_in(2).then_some(true),
                ..Exit::default()
            },
            starts: self.starts,
            local_proof: dice.one_in(2),
        };
    }
    /// Carries out a step. Returns what a supervisor or provider refuses.
    fn act(
        &mut self,
        step: &Step,
        dice: &mut Dice,
        trouble: bool,
        deleted: bool,
    ) -> Result<(), Cause> {
        let guest_up = self.machine == Machine::Running;
        match step {
            Step::Create { .. } => {
                assert_eq!(self.machine, Machine::Absent, "a second machine");
                self.machine = Machine::Running;
                self.machines += 1;
                self.runtime = Runtime::NotStarted;
                self.fenced = false;
                (self.installed, self.previous) = (OLD, None);
                self.launcher_proven = false;
            }
            Step::Wake => {
                if self.machine == Machine::Absent {
                    return Err(Cause::MachineMissing);
                }
                self.machine = Machine::Running;
            }
            Step::Sleep { .. } if self.machine == Machine::Absent => {
                return Err(Cause::MachineMissing);
            }
            Step::Sleep { .. } => self.power_off(Machine::Asleep),
            Step::Remove => {
                assert!(
                    deleted || self.machine == Machine::Absent || self.storage != Storage::Enrolled,
                    "removed a machine with work that is in no archive"
                );
                self.power_off(Machine::Absent);
            }
            Step::Capture => {
                assert_ne!(self.runtime, Runtime::Serving, "captured while it works");
                if self.machine == Machine::Absent {
                    return Err(Cause::MachineMissing);
                }
                self.storage = Storage::Captured;
            }
            _ if !guest_up => return Err(Cause::ProviderUnavailable),
            Step::Start { .. } | Step::Repair => {
                let cold = self.runtime != Runtime::Parked;
                self.fenced &= !matches!(step, Step::Repair);
                if self.fenced {
                    return Err(Cause::GuestFenced);
                }
                self.starts += 1;
                if cold && self.fault(self.installed) == Some(Fault::RefusedLater) {
                    self.runtime = Runtime::NotStarted;
                    return Err(Cause::BinaryCannotStart);
                }
                if trouble && dice.one_in(3) {
                    self.killed(dice);
                } else if trouble && dice.one_in(4) {
                    return Err(Cause::ResumeUnconfirmed);
                } else if trouble && dice.one_in(5) {
                    self.runtime = Runtime::Unreachable;
                } else {
                    self.runtime = Runtime::Serving;
                    self.storage = Storage::Enrolled;
                }
            }
            Step::Quiesce { full } => {
                if trouble && dice.one_in(3) {
                    return Err(Cause::QuiesceUnanswered);
                }
                self.runtime = if *full {
                    Runtime::NotStarted
                } else {
                    Runtime::Parked
                };
            }
            Step::PrepareLauncher => {
                if trouble && dice.one_in(3) {
                    return Err(Cause::LauncherUnproven);
                }
                self.launcher_proven = true;
            }
            Step::Swap { to, order } => {
                assert_eq!(order.previous, self.installed.to_string());
                // A turn began meanwhile, or the runtime went away.
                if self.runtime != Runtime::Serving || trouble && dice.one_in(4) {
                    return Err(Cause::GuestBusy);
                }
                match self.fault(*to) {
                    // The supervisor carries out its order: the version that
                    // served before serves again, and the server withdraws
                    // the release.
                    Some(fault @ (Fault::CannotRun | Fault::EndsEarly)) => {
                        self.target = None;
                        return Err(match fault {
                            Fault::CannotRun => Cause::BinaryCannotStart,
                            _ => Cause::HealthProofFailed,
                        });
                    }
                    _ => {
                        self.previous = Some(self.installed);
                        self.installed = *to;
                        self.starts = 1;
                        if trouble && dice.one_in(5) {
                            self.killed(dice);
                        }
                    }
                }
            }
            Step::Restore { to } => {
                assert!(
                    self.fault(self.installed).is_some(),
                    "replaced a version that works"
                );
                assert_eq!(Some(*to), self.previous);
                self.installed = *to;
                self.previous = None;
                self.target = None;
                self.runtime = Runtime::NotStarted;
                self.starts = 0;
            }
            Step::Look(_) | Step::GiveUp { .. } => {}
        }
        Ok(())
    }
    /// What a look at the computer shows.
    fn guest(&self, dice: &mut Dice, trouble: bool) -> Vec<Sighting> {
        if self.machine != Machine::Running {
            return vec![Sighting::Machine(self.machine)];
        }
        vec![
            Sighting::Installed {
                installed: self.installed,
                previous: self.previous,
            },
            Sighting::Runtime {
                runtime: self.runtime.clone(),
                version: Some(self.installed),
            },
            Sighting::Guest(GuestAbility {
                launcher_proven: self.launcher_proven,
                memory_sleep: true,
            }),
            Sighting::Release {
                target: self.target,
                staged: self.target.filter(|_| !(trouble && dice.one_in(3))),
            },
            Sighting::SwapSafety(if trouble && dice.one_in(3) {
                SwapSafety::Busy
            } else {
                SwapSafety::Safe
            }),
        ]
    }
}

/// Carries out the calls whose time has come.
fn land(
    world: &mut World,
    landing: &mut Vec<(Millis, u32, Step)>,
    now: Millis,
    dice: &mut Dice,
    trouble: bool,
    deleted: bool,
) {
    for (_, machine, step) in landing.extract_if(.., |(at, ..)| *at <= now) {
        if machine != world.machines {
            continue;
        }
        let _ = world.act(&step, dice, trouble, deleted);
    }
}

/// Runs one computer through random wishes while calls fail, land late or
/// not at all, replies are lost, late or doubled, runtimes and machines die,
/// releases are bad and the clock jumps; then lets the trouble end and checks
/// that it arrives where it is wanted. Returns the kinds of steps it took.
fn simulate(seed: u64, trail: &mut Vec<String>) -> Vec<StepKind> {
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let faults = [NEW, NEWER].map(|version| {
        let fault = match dice.roll(6) {
            0 => Some(Fault::CannotRun),
            1 => Some(Fault::EndsEarly),
            2 => Some(Fault::RefusedLater),
            _ => None,
        };
        (version, fault)
    });
    let mut world = World {
        machine: Machine::Absent,
        runtime: Runtime::NotStarted,
        storage: Storage::NotEnrolled,
        starts: 0,
        installed: OLD,
        previous: None,
        target: None,
        faults: [(OLD, None), faults[0], faults[1]],
        launcher_proven: false,
        lost: false,
        fenced: false,
        machines: 0,
    };
    let mut record = Record {
        generation: 1,
        desired: Desired {
            presence: Presence::Asleep,
            awake_until: 0,
            base: None,
            keep_until: 0,
        },
        observed: Observed::default(),
    };
    let mut now = NOW;
    let calm = NOW + 90 * MINUTE;
    let mut last_wish = None;
    let mut taken = vec![];
    // Calls that the provider carries out later, and answers on their way.
    let mut landing: Vec<(Millis, u32, Step)> = vec![];
    let mut answers: Vec<(Millis, Sighting)> = vec![];
    for turn in 0..5_000u32 {
        assert!(turn < 4_999, "seed {seed}: never settles: {record:?}");
        let trouble = now < calm;
        if trouble && dice.one_in(12) {
            let wish = match dice.roll(32) {
                0..=15 => Intent::NeedAwake {
                    reason: AwakeReason::Message,
                },
                16..=23 => Intent::WantAsleep {
                    reason: AsleepReason::User,
                },
                24..=27 => Intent::WantArchived,
                28 if dice.one_in(4) => Intent::WantDeleted,
                _ => Intent::WantBase {
                    release: format!("base-{}", dice.roll(3)),
                },
            };
            if wish == Intent::WantArchived {
                record.desired.keep_until = now + dice.roll(120 * MINUTE as u64) as Millis;
            }
            assert_eq!(
                record.intend(&wish, now),
                record.desired.presence != Presence::Deleted || wish == Intent::WantDeleted
            );
        }
        if trouble {
            if dice.one_in(20) {
                world.target = Some(if dice.one_in(2) { NEW } else { NEWER })
                    .filter(|target| *target != world.installed);
            }
            if world.runtime == Runtime::Serving && dice.one_in(40) {
                match dice.roll(2) {
                    0 => world.killed(&mut dice),
                    _ => world.runtime = Runtime::Unreachable,
                }
            }
            world.fenced |= world.machine == Machine::Asleep && dice.one_in(60);
            if dice.one_in(1_500) && world.machine != Machine::Absent {
                world.lost |= world.storage == Storage::Enrolled;
                world.power_off(Machine::Absent);
            }
            match dice.roll(500) {
                0 | 1 => now -= dice.roll(MINUTE as u64) as Millis,
                2 => now += dice.roll(180 * MINUTE as u64) as Millis,
                _ => {}
            }
        } else if world.runtime == Runtime::Unreachable {
            world.runtime = Runtime::Serving;
            world.storage = Storage::Enrolled;
        }
        let deleted = record.desired.presence == Presence::Deleted;
        land(&mut world, &mut landing, now, &mut dice, trouble, deleted);
        for (_, seen) in answers.extract_if(.., |(at, _)| *at <= now) {
            record.saw(
                Fact {
                    generation: 1,
                    seen,
                },
                now,
            );
        }
        if !trouble && last_wish.is_none() {
            // The last word, with a clean slate, as a person would give it.
            let wish = match dice.roll(12) {
                0..=2 => Intent::WantAsleep {
                    reason: AsleepReason::User,
                },
                3 => Intent::WantArchived,
                4 => Intent::WantDeleted,
                _ => Intent::Retry,
            };
            record.intend(&wish, now);
            last_wish = Some(wish);
        }
        let decision = step(&record.desired, &record.observed, now);
        trail.push(format!(
            "{:>6}s wants {:?} until {}s, there {:?}/{:?}/{:?}/{}: {:?} {:?}",
            (now - NOW) / 1_000,
            record.desired.presence,
            (record.desired.awake_until - NOW) / 1_000,
            world.machine,
            world.runtime,
            world.storage,
            &world.installed.to_string()[..2],
            decision.because,
            decision.step,
        ));
        if let Because::StepOver(cause) = decision.because {
            record.failed(cause, now);
            continue;
        }
        let Some(next) = decision.step else {
            let archiving = record.desired.presence == Presence::Archived
                && world.machine != Machine::Absent
                && !world.lost;
            // It may still believe what was so before the trouble ended.
            let looked = record.desired.presence != Presence::Awake
                || matches!(&record.observed.runtime, Some(seen) if seen.at >= calm);
            if decision.because == Because::Met && last_wish.is_some() && !archiving && looked {
                break;
            }
            // Something else may wake us sooner than planned.
            let gap = decision.check_at - now;
            now += if trouble && gap > MINUTE {
                1 + dice.roll(MINUTE as u64) as Millis
            } else {
                gap
            };
            continue;
        };
        let saw = |record: &mut Record, seen, now| {
            record.saw(
                Fact {
                    generation: 1,
                    seen,
                },
                now,
            )
        };
        now += 1 + dice.roll(2_000) as Millis;
        // A call that lands while we ask is seen by the answer.
        land(&mut world, &mut landing, now, &mut dice, trouble, deleted);
        match &next {
            Step::Look(Subject::Machine) => {
                if !(trouble && dice.one_in(4)) {
                    saw(&mut record, Sighting::Machine(world.machine), now);
                }
                continue;
            }
            Step::Look(Subject::Records) => {
                if trouble && dice.one_in(4) {
                    continue;
                }
                saw(&mut record, Sighting::Storage(world.storage), now);
                // No child job, and no archive: it never started.
                if let Some(step) = &record.observed.in_progress
                    && step.kind == StepKind::Capture
                {
                    let id = step.id.clone();
                    let cause = Cause::ProviderUnavailable;
                    saw(&mut record, Sighting::StepFailed { id, cause }, now);
                }
                continue;
            }
            Step::Look(Subject::Guest) => {
                for seen in world.guest(&mut dice, trouble) {
                    saw(&mut record, seen, now);
                }
                continue;
            }
            _ => taken.push(next.kind()),
        }
        // The rule is about a machine that sleeps with the archived work; one
        // half rebuilt from an archive holds nothing worth keeping.
        if next == Step::Remove
            && record.desired.presence == Presence::Archived
            && world.machine == Machine::Asleep
        {
            assert!(
                now >= record.desired.keep_until,
                "seed {seed}: an archived machine was removed too early"
            );
        }
        let id = turn.to_string();
        record.begin(id.clone(), &next, now);
        let begun = now;
        if let Step::Create { .. } = next
            && record.observed.version.base.is_none()
        {
            record.observed.version.base = Some("base-0".into());
        }
        if matches!(next, Step::GiveUp { .. }) {
            assert!(
                matches!(world.machine, Machine::Asleep | Machine::Absent),
                "seed {seed}: gave up with the machine {:?}",
                world.machine
            );
            continue;
        }
        now += 1 + dice.roll(20_000) as Millis;
        // Some calls never arrive, some are carried out later, and some
        // answers are lost.
        let fate = if trouble { dice.roll(8) } else { 7 };
        let provider = matches!(
            next.kind(),
            StepKind::Create | StepKind::Wake | StepKind::Sleep | StepKind::Remove
        );
        match fate {
            1 if provider => {
                landing.push((
                    begun + dice.roll(deadlines::EFFECT_SETTLE as u64 - 1_000) as Millis,
                    world.machines,
                    next,
                ));
                continue;
            }
            0 | 1 => continue,
            _ => {}
        }
        let deleted = record.desired.presence == Presence::Deleted;
        let result = world.act(&next, &mut dice, trouble, deleted);
        let answer = match result {
            Err(cause) => Sighting::StepFailed { id, cause },
            Ok(()) => Sighting::StepAccepted { id },
        };
        if fate == 2 {
            if dice.one_in(2) {
                answers.push((now + dice.roll(5 * MINUTE as u64) as Millis, answer));
            }
            continue;
        }
        if fate == 3 {
            // The same answer again, long after.
            answers.push((
                now + dice.roll(20 * MINUTE as u64) as Millis,
                answer.clone(),
            ));
        }
        let worked = matches!(answer, Sighting::StepAccepted { .. });
        saw(&mut record, answer, now);
        if worked {
            if world.storage == Storage::Captured {
                saw(&mut record, Sighting::Storage(Storage::Captured), now);
            }
            for seen in world.guest(&mut dice, trouble) {
                saw(&mut record, seen, now);
            }
        }
    }
    let off = matches!(world.machine, Machine::Asleep | Machine::Absent);
    let failure = record.observed.failure;
    match record.desired.presence {
        Presence::Deleted | Presence::Archived => assert!(
            world.machine == Machine::Absent || world.lost && off,
            "seed {seed}: {:?} is {:?}",
            record.desired.presence,
            world.machine
        ),
        _ if last_wish != Some(Intent::Retry) => {
            assert!(off, "seed {seed}: {:?}", world.machine);
        }
        _ if world.runtime == Runtime::Serving => {}
        // Its work is gone, or no version is left that starts: it says so,
        // asleep.
        _ => {
            let hopeless = world.lost || world.fault(world.installed).is_some();
            assert!(
                hopeless && off && failure.is_some_and(|f| f.given_up),
                "seed {seed}: {:?}/{:?}, {failure:?}",
                world.machine,
                world.runtime
            );
        }
    }
    assert!(taken.len() < 1_000, "seed {seed}: {} changes", taken.len());
    taken
}

#[test]
fn whatever_fails_on_the_way_a_computer_ends_as_wanted() {
    let mut wrong = 0;
    let mut taken = std::collections::HashMap::<StepKind, usize>::new();
    let seeds = std::env::var("ZUSE_SIMULATED_COMPUTERS")
        .ok()
        .and_then(|seeds| seeds.parse().ok())
        .unwrap_or(3_000u64);
    for seed in 1..=seeds {
        let mut trail = Vec::new();
        let run = std::panic::AssertUnwindSafe(|| simulate(seed, &mut trail));
        match std::panic::catch_unwind(run) {
            Ok(steps) => {
                for step in steps {
                    *taken.entry(step).or_default() += 1;
                }
            }
            Err(_) => {
                wrong += 1;
                if wrong <= 6 {
                    let from = trail.len().saturating_sub(40);
                    println!(
                        "seed {seed}, its last decisions:\n{}",
                        trail[from..].join("\n")
                    );
                }
            }
        }
    }
    println!("{seeds} computers, steps taken: {taken:?}");
    assert_eq!(wrong, 0, "runs that ended wrong");
    // Green says nothing about a step that never happened.
    for kind in [
        StepKind::Create,
        StepKind::Wake,
        StepKind::Start,
        StepKind::Quiesce,
        StepKind::Sleep,
        StepKind::PrepareLauncher,
        StepKind::Swap,
        StepKind::Restore,
        StepKind::Repair,
        StepKind::Capture,
        StepKind::Remove,
        StepKind::GiveUp,
    ] {
        let times = taken.get(&kind).copied().unwrap_or(0);
        assert!(times as u64 > seeds / 200, "{kind:?} only {times} times");
    }
}

#[test]
fn waits_between_tries_grow_and_stay_bounded() {
    let waits: Vec<_> = (1..40).map(backoff).collect();
    assert!(waits.windows(2).all(|pair| pair[0] <= pair[1]));
    assert_eq!(waits.last(), Some(&deadlines::BACKOFF_MAX));
}

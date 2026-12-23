//! What to do next for one computer. Pure: the same inputs always give the
//! same decision, and it reads no clock.
//!
//! ```text
//! a provider call with an unknown outcome ─▶ look, never act on top of it
//! a step in progress                      ─▶ wait, until its deadline
//! otherwise, by what is wanted:
//!   deleted  ─▶ remove
//!   asleep   ─▶ quiesce, sleep
//!   archived ─▶ quiesce, sleep, capture, remove
//!   new base ─▶ the same, then create from the archive
//!   awake    ─▶ create, wake, start; once it serves: update when safe
//! ```
use super::{
    cause,
    deadlines::{self, backoff, look_gap},
    policy::{Action, Limit, policy},
    record::{
        Desired, Effect, Failure, InProgress, Machine, Millis, Observed, Presence, Runtime, Seen,
        Source, Step, StepKind, Storage, Subject, SwapSafety,
    },
};
use zuse_protocol::computer_control::{Cause, RestoreTrigger, StandingOrder};

/// When the supervisor puts `previous` back after a swap. Decided before the
/// swap, because afterwards nobody may be able to reach the computer.
pub(crate) fn standing_order(previous: String) -> StandingOrder {
    StandingOrder {
        previous,
        proof_within_ms: deadlines::PROOF_WITHIN as u32,
        exits_before_proof: 2,
        restore_on: vec![
            RestoreTrigger::CannotExec,
            RestoreTrigger::LauncherRefused,
            RestoreTrigger::ExitedBeforeProof,
            RestoreTrigger::NoProofInTime,
        ],
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub step: Option<Step>,
    /// When to decide again if nothing happens before.
    pub check_at: Millis,
    pub because: Because,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Because {
    /// The computer is as wanted.
    Met,
    /// Closing the gap between what is wanted and what is there.
    Wanted(Presence),
    NewBase,
    Update,
    /// Something needed for the decision is missing or too old.
    NotKnown,
    Waiting(StepKind),
    /// The step in progress is over without its result. The caller records
    /// the failure and decides again.
    StepOver(Cause),
    /// Handling a failure, or waiting before the next try.
    Failed(Cause),
}

enum Goal {
    Deleted,
    Archived,
    Asleep,
    NewBase,
    Awake,
}

pub fn step(desired: &Desired, observed: &Observed, now: Millis) -> Decision {
    let at = At {
        desired,
        o: observed,
        now,
    };
    let goal = at.goal();
    if let Some(decision) = at.in_progress(&goal) {
        return decision;
    }
    match goal {
        Goal::Deleted => at.deleted(),
        Goal::Archived => at.archived(),
        Goal::Asleep => at.asleep(),
        Goal::NewBase => at.new_base(),
        Goal::Awake => at.awake(),
    }
}

/// One moment: what is wanted, what is there, and the time.
struct At<'a> {
    desired: &'a Desired,
    o: &'a Observed,
    now: Millis,
}

impl At<'_> {
    fn goal(&self) -> Goal {
        let gave_up = self.o.failure.is_some_and(|f| f.given_up);
        match self.desired.presence {
            Presence::Deleted => Goal::Deleted,
            _ if gave_up => Goal::Asleep,
            Presence::Archived => Goal::Archived,
            Presence::Awake if self.o.wanted_awake(self.desired, self.now) => {
                if self.o.on_wanted_base(self.desired) {
                    Goal::Awake
                } else {
                    Goal::NewBase
                }
            }
            _ => Goal::Asleep,
        }
    }

    // ------------------------------------------------------------- answers
    fn act(&self, step: Step, because: Because) -> Decision {
        Decision {
            step: Some(step),
            check_at: self.now + deadlines::LOOK_EVERY,
            because,
        }
    }
    fn wait(&self, until: Millis, because: Because) -> Decision {
        Decision {
            step: None,
            check_at: until.max(self.now + 1),
            because,
        }
    }
    fn at_rest(&self) -> Decision {
        self.wait(self.now + deadlines::REST_RECHECK, Because::Met)
    }
    /// Looks, unless we did a moment ago. `by`: decide again then at the
    /// latest.
    fn look(&self, subject: Subject, by: Millis, because: Because) -> Decision {
        let seen = match subject {
            Subject::Machine => self.o.machine.map(|seen| seen.at),
            Subject::Guest => self.o.runtime.as_ref().map(|seen| seen.at),
            Subject::Records => self.o.storage_at,
        };
        let since = self
            .o
            .in_progress
            .as_ref()
            .map_or(Millis::MIN, |step| step.started_at);
        let next = match seen {
            Some(at) if at >= since => at + look_gap(self.now - at),
            _ => self.now,
        };
        if next <= self.now {
            Decision {
                step: Some(Step::Look(subject)),
                check_at: (self.now + deadlines::LOOK_EVERY).min(by.max(self.now + 1)),
                because,
            }
        } else {
            self.wait(next.min(by), because)
        }
    }

    // --------------------------------------------------------------- facts
    fn machine(&self) -> Option<Machine> {
        self.o.machine.map(|seen| seen.value)
    }
    /// The machine's state, when recent enough to change it on.
    fn fresh_machine(&self) -> Option<Machine> {
        self.o
            .machine
            .filter(|seen| self.now - seen.at <= deadlines::MACHINE_FRESH)
            .map(|seen| seen.value)
    }
    fn runtime(&self) -> Option<&Runtime> {
        self.o.runtime.as_ref().map(|seen| &seen.value)
    }

    // ------------------------------------------------- the step in progress
    fn in_progress(&self, goal: &Goal) -> Option<Decision> {
        let step = self.o.in_progress.as_ref()?;
        if self.o.finished(step) {
            return None;
        }
        let machine_step = matches!(
            step.kind,
            StepKind::Create | StepKind::Wake | StepKind::Sleep | StepKind::Remove
        );
        if machine_step && step.effect == Effect::Unknown {
            // The call may still land. Only a look taken after it has
            // settled says that it did not.
            let settled = step.started_at + deadlines::EFFECT_SETTLE;
            return Some(match self.o.machine {
                Some(seen) if seen.at >= settled => self.over(Cause::ProviderOutcomeUnknown),
                _ if self.now >= settled => Decision {
                    step: Some(Step::Look(Subject::Machine)),
                    check_at: self.now + deadlines::LOOK_EVERY,
                    because: Because::NotKnown,
                },
                _ => self.look(Subject::Machine, settled, Because::Waiting(step.kind)),
            });
        }
        if self.gives_way(step, goal) {
            return None;
        }
        if self.now >= step.deadline_at {
            // An answer that came after its deadline, or a worker that was
            // away: the machine may well be there. Judge what it is now.
            if machine_step && self.o.machine.is_none_or(|seen| seen.at < step.deadline_at) {
                return Some(Decision {
                    step: Some(Step::Look(Subject::Machine)),
                    check_at: self.now + deadlines::LOOK_EVERY,
                    because: Because::NotKnown,
                });
            }
            return Some(self.over(cause::of_timeout(step.kind)));
        }
        let because = Because::Waiting(step.kind);
        Some(match step.kind {
            _ if machine_step => self.look(Subject::Machine, step.deadline_at, because),
            // The child job reports on its own, and that report can be lost.
            StepKind::Capture => self.look(Subject::Records, step.deadline_at, because),
            _ => self.look(Subject::Guest, step.deadline_at, because),
        })
    }
    fn over(&self, cause: Cause) -> Decision {
        Decision {
            step: None,
            check_at: self.now,
            because: Because::StepOver(cause),
        }
    }
    /// Whether a step in progress may be dropped for what is wanted now.
    /// Never a swap: half of one is no version at all.
    fn gives_way(&self, step: &InProgress, goal: &Goal) -> bool {
        match goal {
            // A create under way has to be seen through: once this is
            // deleted, nobody looks for its machine any more.
            Goal::Deleted => match step.kind {
                StepKind::Remove => false,
                StepKind::Create => self.o.machine.is_some_and(|seen| {
                    seen.at >= step.started_at && seen.value != Machine::Absent
                }),
                _ => true,
            },
            Goal::Asleep => matches!(
                step.kind,
                StepKind::Start | StepKind::Repair | StepKind::PrepareLauncher | StepKind::Capture
            ),
            Goal::Awake => step.kind == StepKind::Capture,
            Goal::Archived | Goal::NewBase => step.kind == StepKind::PrepareLauncher,
        }
    }

    // --------------------------------------------------------------- goals
    fn deleted(&self) -> Decision {
        let because = Because::Wanted(Presence::Deleted);
        match self.machine() {
            Some(Machine::Absent) => self.at_rest(),
            None => self.look(Subject::Machine, Millis::MAX, Because::NotKnown),
            Some(_) => self
                .hold_off()
                .unwrap_or_else(|| self.act(Step::Remove, because)),
        }
    }

    /// Never gives up: a machine that should sleep is tried until it does.
    fn asleep(&self) -> Decision {
        let because = Because::Wanted(Presence::Asleep);
        match self.machine() {
            Some(Machine::Asleep | Machine::Absent) => return self.at_rest(),
            None => return self.look(Subject::Machine, Millis::MAX, Because::NotKnown),
            Some(_) => {}
        }
        let failure = self
            .o
            .failure
            .filter(|f| !matches!(f.cause, Cause::LauncherUnproven | Cause::OutOfMemory));
        let asked = failure.is_some_and(|f| {
            f.cause == Cause::QuiesceUnanswered
                || self.now - f.first_at >= deadlines::deadline(StepKind::Quiesce)
        });
        if failure.is_some_and(|f| f.cause != Cause::QuiesceUnanswered)
            && let Some(wait) = self.hold_off()
        {
            return wait;
        }
        if self.machine() == Some(Machine::Running) && !asked {
            match self.runtime() {
                Some(Runtime::Serving | Runtime::Starting) => {
                    return self.act(Step::Quiesce { full: false }, because);
                }
                None => return self.look(Subject::Guest, Millis::MAX, Because::NotKnown),
                _ => {}
            }
        }
        let memory = self.o.guest.memory_sleep && self.runtime() == Some(&Runtime::Parked);
        self.act(Step::Sleep { memory }, because)
    }

    fn archived(&self) -> Decision {
        let because = Because::Wanted(Presence::Archived);
        if self.machine() == Some(Machine::Absent)
            && self.o.storage != Storage::Enrolled
            && !self.o.maybe_working
        {
            return self.at_rest();
        }
        // Its machine stays for a while, so that taking it back out of the
        // archive is only a wake.
        if self.machine() == Some(Machine::Asleep)
            && self.now < self.desired.keep_until
            && self.o.in_progress.is_none()
        {
            return self.wait(
                self.desired
                    .keep_until
                    .min(self.now + deadlines::REST_RECHECK),
                Because::Met,
            );
        }
        if self.o.storage == Storage::Enrolled {
            return self.captured_first(because);
        }
        self.remove_for(because)
    }

    fn new_base(&self) -> Decision {
        if self.o.storage == Storage::Enrolled {
            return self.captured_first(Because::NewBase);
        }
        match self.fresh_machine() {
            None => self.look(Subject::Machine, Millis::MAX, Because::NotKnown),
            Some(Machine::Absent) => self
                .handled()
                .unwrap_or_else(|| self.create(Because::NewBase)),
            Some(_) => self.remove_for(Because::NewBase),
        }
    }
    fn remove_for(&self, because: Because) -> Decision {
        if let Some(decision) = self.handled() {
            return decision;
        }
        match self.fresh_machine() {
            None => self.look(Subject::Machine, Millis::MAX, Because::NotKnown),
            // A start whose answer was lost may have done work since. It is
            // safe to ask only once nothing can run any more.
            Some(Machine::Asleep | Machine::Absent) if self.o.maybe_working => {
                self.look(Subject::Records, Millis::MAX, Because::NotKnown)
            }
            Some(_) if self.o.maybe_working => self.act(Step::Sleep { memory: false }, because),
            Some(_) => self.act(Step::Remove, because),
        }
    }
    /// Everything up to a verified archive: the runtime ends in its own
    /// words, the machine sleeps, then the capture.
    fn captured_first(&self, because: Because) -> Decision {
        if let Some(decision) = self.handled() {
            return decision;
        }
        let Some(machine) = self.fresh_machine() else {
            return self.look(Subject::Machine, Millis::MAX, Because::NotKnown);
        };
        let step = match (machine, self.runtime()) {
            (Machine::Absent, _) => return self.work_is_gone(),
            // Its memory holds work that is not on disk as a clean stop.
            (Machine::Asleep | Machine::Standby, Some(Runtime::Parked)) => Step::Wake,
            (Machine::Asleep, _) => Step::Capture,
            (Machine::Running, Some(Runtime::Parked)) => self.start(false),
            (
                Machine::Running,
                Some(Runtime::Serving | Runtime::Starting | Runtime::Unreachable),
            ) => Step::Quiesce { full: true },
            (Machine::Running, None) => {
                return self.look(Subject::Guest, Millis::MAX, Because::NotKnown);
            }
            _ => Step::Sleep { memory: false },
        };
        self.act(step, because)
    }

    fn awake(&self) -> Decision {
        let because = Because::Wanted(Presence::Awake);
        if let Some(Seen {
            value: Runtime::Serving,
            at,
        }) = self.o.runtime
            && self.machine() == Some(Machine::Running)
        {
            return self.serving(at);
        }
        if let Some(decision) = self.handled() {
            return decision;
        }
        let Some(machine) = self.fresh_machine() else {
            return self.look(Subject::Machine, self.give_up_at(), Because::NotKnown);
        };
        match machine {
            Machine::Absent => self.create(because),
            Machine::Asleep | Machine::Standby => self.act(Step::Wake, because),
            Machine::Starting => self.look(Subject::Machine, self.give_up_at(), because),
            Machine::Running => match self.runtime() {
                None => self.look(Subject::Guest, self.give_up_at(), Because::NotKnown),
                Some(Runtime::Starting | Runtime::Unreachable) => {
                    self.look(Subject::Guest, self.give_up_at(), because)
                }
                Some(_) => self.act(self.start(false), because),
            },
        }
    }

    /// The computer does what it should; see whether it can get better.
    fn serving(&self, seen: Millis) -> Decision {
        let silent = seen + deadlines::RUNTIME_SILENT;
        if self.now >= silent {
            return self.look(Subject::Guest, self.desired.awake_until, Because::NotKnown);
        }
        let mut next = silent
            .min(self.desired.awake_until)
            .min(self.now + deadlines::AWAKE_RECHECK);
        let version = &self.o.version;
        if let (Some(target), Some(installed)) = (version.target, version.installed)
            && target != installed
            && self.o.swap_safe == SwapSafety::Safe
        {
            if !self.o.guest.launcher_proven {
                let tried = self
                    .o
                    .failure
                    .filter(|f| f.cause == Cause::LauncherUnproven);
                match tried {
                    Some(f) if self.exceeded(&f) => {}
                    Some(f) if self.now < f.at + backoff(f.count) => {
                        next = next.min(f.at + backoff(f.count));
                    }
                    _ => return self.act(Step::PrepareLauncher, Because::Update),
                }
            } else if version.staged == Some(target) {
                let order = standing_order(installed.to_string());
                return self.act(Step::Swap { to: target, order }, Because::Update);
            }
        }
        self.wait(next, Because::Met)
    }

    // --------------------------------------------------------------- parts
    fn start(&self, new_grant: bool) -> Step {
        Step::Start {
            version: self.o.version.installed,
            new_grant,
        }
    }
    fn create(&self, because: Because) -> Decision {
        if self.o.maybe_working {
            return self.look(Subject::Records, Millis::MAX, Because::NotKnown);
        }
        match self.o.storage {
            Storage::NotEnrolled => self.act(Step::Create { from: Source::Base }, because),
            Storage::Captured => self.act(
                Step::Create {
                    from: Source::Archive,
                },
                because,
            ),
            // Its files were on the machine that is gone.
            Storage::Enrolled => self.work_is_gone(),
        }
    }

    /// No machine, and as far as we know no archive either. The report of a
    /// capture can be lost, so our records are asked before this is said.
    fn work_is_gone(&self) -> Decision {
        match self.o.storage_at {
            Some(at) if self.now - at <= deadlines::MACHINE_FRESH => {
                self.give_up(Cause::MachineMissing)
            }
            _ => self.look(Subject::Records, Millis::MAX, Because::NotKnown),
        }
    }

    // ------------------------------------------------------------ failures
    fn exceeded(&self, f: &Failure) -> bool {
        match policy(f.cause).limit {
            Limit::Times(times) => f.count > times,
            Limit::For(time) => self.now - f.first_at >= time,
        }
    }
    /// The wait before the next try, if it is not over.
    fn hold_off(&self) -> Option<Decision> {
        let f = self.o.failure?;
        let next = f.at + backoff(f.count);
        (self.now < next).then(|| self.wait(next, Because::Failed(f.cause)))
    }
    /// When a computer that should be awake and is not stops trying.
    fn give_up_at(&self) -> Millis {
        let within = match (self.runtime(), self.o.storage) {
            (Some(Runtime::Unreachable), _) if self.machine() == Some(Machine::Running) => {
                deadlines::UNREACHABLE_WITHIN
            }
            (_, Storage::Captured) => deadlines::RESTORED_WITHIN,
            _ => deadlines::AWAKE_WITHIN,
        };
        self.o
            .unmet_since
            .map_or(Millis::MAX, |since| since.saturating_add(within))
    }
    fn rebuild_overdue(&self) -> bool {
        self.o
            .wished_at
            .is_some_and(|at| self.now - at >= deadlines::REBUILT_WITHIN)
    }
    /// What the last failure asks for, or `None` to go on as usual.
    fn handled(&self) -> Option<Decision> {
        let failure = self
            .o
            .failure
            .filter(|f| f.cause != Cause::LauncherUnproven);
        let limit = match self.goal() {
            Goal::Awake => self.give_up_at(),
            Goal::NewBase if self.rebuild_overdue() => self.now,
            _ => failure.map_or(Millis::MAX, |f| f.first_at + deadlines::RESTORED_WITHIN),
        };
        if self.now >= limit {
            let cause = match (failure, self.runtime()) {
                (Some(failure), _) => failure.cause,
                (None, Some(Runtime::Unreachable)) => Cause::ServerUnreachable,
                (None, _) => Cause::Unrecognized,
            };
            return Some(self.give_up(cause));
        }
        let failure = failure?;
        let because = Because::Failed(failure.cause);
        let policy = policy(failure.cause);
        let action = if self.exceeded(&failure) {
            policy.then
        } else {
            policy.action
        };
        let running = self.fresh_machine() == Some(Machine::Running);
        let action = match action {
            Action::Restore if self.previous().is_none() => Action::GiveUp,
            // A version that worked here did not stop being able to.
            Action::Restore
                if failure.cause == Cause::HealthProofFailed && self.o.proven_here() =>
            {
                Action::Repair
            }
            action => action,
        };
        match action {
            Action::Repair if failure.repaired => return Some(self.give_up(failure.cause)),
            Action::GiveUp => return Some(self.give_up(failure.cause)),
            // The guest has to run before anything can be done in it.
            Action::Restore | Action::Repair | Action::NewGrant if !running => return None,
            _ => {}
        }
        if let Some(wait) = self.hold_off() {
            return Some(wait);
        }
        match action {
            Action::Restore => self
                .previous()
                .map(|to| self.act(Step::Restore { to }, because)),
            Action::Repair => Some(self.act(Step::Repair, because)),
            Action::NewGrant => Some(self.act(self.start(true), because)),
            Action::LookThenRetry
                if running && self.o.runtime.as_ref().is_none_or(|r| r.at <= failure.at) =>
            {
                Some(self.look(Subject::Guest, limit, because))
            }
            _ => None,
        }
    }
    fn previous(&self) -> Option<super::record::Sha256> {
        let version = &self.o.version;
        version
            .previous
            .filter(|previous| Some(*previous) != version.installed)
    }
    /// Stops trying, once nothing is left running.
    fn give_up(&self, cause: Cause) -> Decision {
        let because = Because::Failed(cause);
        match self.machine() {
            // Said for the last time only of what was seen a moment ago:
            // nobody looks again afterwards.
            Some(Machine::Asleep | Machine::Absent) if self.fresh_machine().is_some() => {
                self.act(Step::GiveUp { cause }, because)
            }
            None | Some(Machine::Asleep | Machine::Absent) => {
                self.look(Subject::Machine, Millis::MAX, because)
            }
            Some(_) => self
                .hold_off()
                .unwrap_or_else(|| self.act(Step::Sleep { memory: false }, because)),
        }
    }
}

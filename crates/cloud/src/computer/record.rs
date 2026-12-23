//! What the controller knows about one computer, and how a fact, an intent
//! or a new step changes it. No clock, no database.
use super::{
    cause,
    deadlines::{self, deadline},
};
use serde::{Deserialize, Serialize};
use zuse_protocol::computer_control::{Cause, Exit, StandingOrder};

pub type Millis = i64;

/// A runtime release, by the SHA-256 of its binary.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Sha256([u8; 32]);
impl Sha256 {
    pub const fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}
impl TryFrom<String> for Sha256 {
    type Error = &'static str;
    fn try_from(text: String) -> Result<Self, Self::Error> {
        if !zuse_protocol::computer_control::sha256_valid(&text) {
            return Err("not a release digest");
        }
        let mut bytes = [0; 32];
        for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().chunks_exact(2)) {
            let digit = |b: u8| if b < b'a' { b - b'0' } else { b - b'a' + 10 };
            *byte = digit(pair[0]) << 4 | digit(pair[1]);
        }
        Ok(Self(bytes))
    }
}
impl From<Sha256> for String {
    fn from(sha: Sha256) -> Self {
        sha.to_string()
    }
}
impl std::fmt::Display for Sha256 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}
impl std::fmt::Debug for Sha256 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02x}{:02x}…", self.0[0], self.0[1])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Presence {
    /// Until [`Desired::awake_until`].
    Awake,
    Asleep,
    /// Captured, verified and removed; the chat stays.
    Archived,
    Deleted,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Desired {
    pub presence: Presence,
    pub awake_until: Millis,
    /// The base it should run on, when that is a choice. `None`: the one it
    /// has.
    pub base: Option<String>,
    /// An archived computer keeps its machine until then. Read from the
    /// workspace each time.
    pub keep_until: Millis,
}

/// A fact and when it was true.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen<T> {
    pub value: T,
    pub at: Millis,
}

/// The provider adapter says which of its states count as asleep
/// (`Provider::completes_sleep`), so a state that still bills is `Standby`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Machine {
    Absent,
    /// Being created or booted.
    Starting,
    Running,
    /// Not running and not finished with its sleep either.
    Standby,
    Asleep,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Runtime {
    NotStarted,
    Starting,
    Serving,
    /// Quiesced with its memory kept.
    Parked,
    Exited {
        exit: Exit,
        /// Starts of this version since the machine booted.
        starts: u32,
        /// It gave its local health proof before it ended.
        #[serde(rename = "localProof")]
        local_proof: bool,
    },
    /// Its process runs, and it does not reach us.
    Unreachable,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Storage {
    #[default]
    NotEnrolled,
    Enrolled,
    /// A verified archive holds everything the computer had when it stopped.
    Captured,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Version {
    pub base: Option<String>,
    /// The runtime binary on the computer.
    pub installed: Option<Sha256>,
    /// The last version seen serving here.
    pub proven: Option<Sha256>,
    /// The version a restore would bring back.
    pub previous: Option<Sha256>,
    /// Downloaded and verified, not installed.
    pub staged: Option<Sha256>,
    /// The release this computer should run, resolved from its channel,
    /// account and base. `None`: nothing better for it.
    pub target: Option<Sha256>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SwapSafety {
    Safe,
    Busy,
    #[default]
    Unknown,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GuestAbility {
    /// Its launcher runs versions other than the base's own.
    pub launcher_proven: bool,
    /// Its provider and runtime can sleep with memory kept.
    pub memory_sleep: bool,
}

/// Everything last seen. Stored as one JSON value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Observed {
    pub machine: Option<Seen<Machine>>,
    pub runtime: Option<Seen<Runtime>>,
    pub version: Version,
    pub guest: GuestAbility,
    pub storage: Storage,
    pub swap_safe: SwapSafety,
    /// When our own records (enrollment, archives) were last read.
    pub storage_at: Option<Millis>,
    /// Something was tried that may have let a runtime work: there may be work that
    /// `storage` does not tell of. Cleared by reading our records once the
    /// machine is off.
    pub maybe_working: bool,
    /// Since when the computer is wanted awake and does not serve.
    pub unmet_since: Option<Millis>,
    /// When somebody asked for it, until it serves them. Such a wish ends by
    /// being met or given up, never as idle time.
    pub wished_at: Option<Millis>,
    /// Whoever asked up to this time had their chance: the computer served
    /// and was put to sleep because nothing held it any more. A message that
    /// no runtime ever takes must not wake it a second time.
    pub answered: Option<Millis>,
    /// Since when we see that the runtime renews nothing.
    pub silent_since: Option<Millis>,
    #[serde(skip)]
    pub in_progress: Option<InProgress>,
    #[serde(skip)]
    pub failure: Option<Failure>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject {
    Machine,
    Guest,
    /// What our own database says: is there work, is it archived, and how is
    /// the child job that archives it.
    Records,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Base,
    Archive,
}
/// The one thing to do next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Get a fresh fact. A guest that does not answer is a fact too
    /// ([`Runtime::Unreachable`]).
    Look(Subject),
    Create {
        from: Source,
    },
    Wake,
    /// Start a runtime, or resume a parked one. `None`: whatever the base
    /// boots. `new_grant`: with a new boot credential.
    Start {
        version: Option<Sha256>,
        new_grant: bool,
    },
    Quiesce {
        full: bool,
    },
    Sleep {
        memory: bool,
    },
    /// Teach an old base's launcher to run newer versions.
    PrepareLauncher,
    Swap {
        to: Sha256,
        order: StandingOrder,
    },
    Restore {
        to: Sha256,
    },
    /// Clear what a dead runtime left behind, then start the same version.
    Repair,
    /// Archive and verify, as a child job that wakes and sleeps the machine
    /// it reads.
    Capture,
    /// Delete the machine.
    Remove,
    /// Stop trying and say why. Its machine is already asleep or gone.
    GiveUp {
        cause: Cause,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StepKind {
    Look,
    Create,
    Wake,
    Start,
    Quiesce,
    Sleep,
    PrepareLauncher,
    Swap,
    Restore,
    Repair,
    Capture,
    Remove,
    GiveUp,
}
impl Step {
    pub fn kind(&self) -> StepKind {
        match self {
            Self::Look(_) => StepKind::Look,
            Self::Create { .. } => StepKind::Create,
            Self::Wake => StepKind::Wake,
            Self::Start { .. } => StepKind::Start,
            Self::Quiesce { .. } => StepKind::Quiesce,
            Self::Sleep { .. } => StepKind::Sleep,
            Self::PrepareLauncher => StepKind::PrepareLauncher,
            Self::Swap { .. } => StepKind::Swap,
            Self::Restore { .. } => StepKind::Restore,
            Self::Repair => StepKind::Repair,
            Self::Capture => StepKind::Capture,
            Self::Remove => StepKind::Remove,
            Self::GiveUp { .. } => StepKind::GiveUp,
        }
    }
}

/// What we know about the call that carries out a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Effect {
    /// Sent, or about to be. It may or may not have happened.
    Unknown,
    Accepted,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InProgress {
    pub id: String,
    pub kind: StepKind,
    /// The version a swap, restore or start is about.
    pub version: Option<Sha256>,
    pub effect: Effect,
    pub started_at: Millis,
    pub deadline_at: Millis,
}
/// Failures of one cause in a row, since the computer last did what we want.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    pub cause: Cause,
    pub count: u32,
    pub first_at: Millis,
    pub at: Millis,
    /// A repair was already tried.
    pub repaired: bool,
    /// Stopped trying. Only a new intent starts again.
    pub given_up: bool,
}

/// Something that was seen, in the life of the computer it was seen in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    pub generation: i64,
    pub seen: Sighting,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sighting {
    Machine(Machine),
    Runtime {
        runtime: Runtime,
        /// The binary that runs or last ran.
        version: Option<Sha256>,
    },
    /// The provider or supervisor took the step's call.
    StepAccepted {
        id: String,
    },
    /// The step in progress did not work.
    StepFailed {
        id: String,
        cause: Cause,
    },
    /// What is installed now, after a swap, restore or attestation.
    Installed {
        installed: Sha256,
        previous: Option<Sha256>,
    },
    Release {
        target: Option<Sha256>,
        staged: Option<Sha256>,
    },
    SwapSafety(SwapSafety),
    Storage(Storage),
    Guest(GuestAbility),
    Base(String),
    /// Work in the computer, and the account's idle time.
    Work {
        work: super::Work,
        idle: Millis,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Record {
    pub generation: i64,
    pub desired: Desired,
    pub observed: Observed,
}
impl Record {
    /// Applies one fact. A fact from another life of the computer changes
    /// nothing.
    pub fn saw(&mut self, fact: Fact, now: Millis) {
        if fact.generation != self.generation {
            return;
        }
        let o = &mut self.observed;
        // Looking twice at one exit is still one exit; the next start counts
        // itself in `starts`.
        let ended_now = matches!(
            &fact.seen,
            Sighting::Runtime { runtime, .. }
                if o.runtime.as_ref().is_none_or(|before| before.value != *runtime)
        );
        match fact.seen {
            Sighting::Machine(machine) => {
                let runs = machine == Machine::Running;
                // A runtime seen before its machine stopped says nothing
                // about the machine's next boot.
                if !runs {
                    let parked = matches!(
                        o.runtime,
                        Some(Seen {
                            value: Runtime::Parked,
                            ..
                        })
                    );
                    if machine == Machine::Absent || !parked {
                        o.runtime = Some(Seen {
                            value: Runtime::NotStarted,
                            at: now,
                        });
                    }
                }
                o.machine = Some(Seen {
                    value: machine,
                    at: now,
                });
            }
            Sighting::Runtime { runtime, version } => {
                if version.is_some() {
                    o.version.installed = version;
                }
                if runtime == Runtime::Serving {
                    o.version.proven = o.version.installed;
                    // What it does from now on is in no archive.
                    o.storage = Storage::Enrolled;
                }
                o.runtime = Some(Seen {
                    value: runtime,
                    at: now,
                });
                o.machine = Some(Seen {
                    value: Machine::Running,
                    at: now,
                });
            }
            Sighting::StepAccepted { id } => {
                if let Some(step) = o.in_progress.as_mut().filter(|step| step.id == id) {
                    step.effect = Effect::Accepted;
                }
            }
            Sighting::StepFailed { id, cause } => {
                if let Some(step) = o.in_progress.as_mut().filter(|step| step.id == id) {
                    // It arrived, and this is its answer.
                    step.effect = Effect::Accepted;
                    self.failed(cause, now);
                }
                return self.settle(now);
            }
            Sighting::Installed {
                installed,
                previous,
            } => {
                o.version.installed = Some(installed);
                o.version.previous = previous;
            }
            Sighting::Release { target, staged } => {
                o.version.target = target;
                o.version.staged = staged;
            }
            Sighting::SwapSafety(safety) => o.swap_safe = safety,
            Sighting::Storage(storage) => {
                o.storage = storage;
                o.storage_at = Some(now);
                // A runtime on a running machine may still enroll after this.
                if matches!(
                    o.machine.map(|seen| seen.value),
                    Some(Machine::Asleep | Machine::Absent)
                ) {
                    o.maybe_working = false;
                }
            }
            Sighting::Guest(ability) => o.guest = ability,
            Sighting::Base(base) => o.version.base = Some(base),
            Sighting::Work { work, idle } => {
                if self.desired.presence == Presence::Awake {
                    let limits = super::Limits::with_idle(idle);
                    self.desired.awake_until = match super::holds(&work, &limits, now) {
                        super::Hold::Until(until, _) => until,
                        super::Hold::None => now,
                    };
                }
            }
        }
        // A runtime that ended is a failure unless we asked for it.
        if let Some(Seen {
            value:
                Runtime::Exited {
                    exit,
                    starts,
                    local_proof,
                },
            ..
        }) = &self.observed.runtime
            && ended_now
            && let Some(cause) =
                cause::of_exit(exit, *local_proof || self.observed.proven_here(), *starts)
            && !matches!(
                self.observed.in_progress.as_ref().map(|step| step.kind),
                Some(StepKind::Quiesce | StepKind::Sleep | StepKind::Remove | StepKind::Swap)
            )
        {
            self.failed(cause, now);
        }
        self.settle(now);
    }

    /// Records that the current step, or the runtime, failed for `cause`.
    pub fn failed(&mut self, cause: Cause, now: Millis) {
        let o = &mut self.observed;
        // The supervisor put the version back that was there before the swap.
        // What the other one did says nothing about it, and the server
        // counts the failed release by itself.
        let version = o.version.installed;
        if matches!(cause, Cause::BinaryCannotStart | Cause::HealthProofFailed)
            && o.in_progress
                .as_ref()
                .is_some_and(|step| step.kind == StepKind::Swap && step.version != version)
        {
            o.in_progress = None;
            return;
        }
        if cause == Cause::MachineMissing {
            // What was seen before is wrong now: look, whatever is wanted.
            o.machine = None;
        }
        // A repair whose request got lost was not tried. The limit on the
        // whole way to serving bounds how often that can happen.
        let repairing = o
            .in_progress
            .take()
            .is_some_and(|step| step.kind == StepKind::Repair && step.effect == Effect::Accepted);
        let before = o.failure.filter(|f| {
            f.cause != Cause::OutOfMemory || now - f.first_at < deadlines::MEMORY_WINDOW
        });
        o.failure = Some(match before {
            Some(before) if before.cause == cause => Failure {
                count: before.count.saturating_add(1),
                at: now,
                repaired: before.repaired || repairing,
                ..before
            },
            before => Failure {
                cause,
                count: 1,
                // The whole attempt is bounded, not each cause in turn.
                // A launcher that would not update is another matter.
                first_at: before
                    .filter(|f| f.cause != Cause::LauncherUnproven)
                    .map_or(now, |f| f.first_at),
                at: now,
                repaired: repairing || before.is_some_and(|f| f.repaired),
                given_up: false,
            },
        });
    }

    /// Starts `step`. The caller has decided on it from this record.
    pub fn begin(&mut self, id: String, step: &Step, now: Millis) {
        // Looking changes nothing, so it takes no slot: it may happen while
        // a step is in progress.
        if matches!(step, Step::Look(_)) {
            return;
        }
        if matches!(step, Step::Create { .. }) {
            // A new machine has none of the old one's versions.
            let o = &mut self.observed;
            if self.desired.base.is_some() && self.desired.base != o.version.base {
                // The time the capture took is not time spent waking up.
                o.unmet_since = Some(now);
            }
            o.version = Version {
                base: self.desired.base.clone().or(o.version.base.take()),
                ..Version::default()
            };
            o.guest = GuestAbility::default();
            o.swap_safe = SwapSafety::Unknown;
        }
        // A machine that runs may start its runtime by itself.
        if matches!(
            step,
            Step::Create { .. } | Step::Wake | Step::Start { .. } | Step::Repair
        ) {
            self.observed.maybe_working = true;
        }
        if let Step::GiveUp { cause } = step {
            self.desired.presence = Presence::Asleep;
            self.observed.wished_at = None;
            let failure = self.observed.failure.get_or_insert(Failure {
                cause: *cause,
                count: 1,
                first_at: now,
                at: now,
                repaired: false,
                given_up: true,
            });
            failure.given_up = true;
            self.observed.in_progress = None;
            return self.settle(now);
        }
        self.observed.in_progress = Some(InProgress {
            id,
            kind: step.kind(),
            version: match step {
                Step::Start { version, .. } => *version,
                Step::Swap { to, .. } | Step::Restore { to } => Some(*to),
                _ => None,
            },
            effect: Effect::Unknown,
            started_at: now,
            deadline_at: now + deadline(step.kind()),
        });
    }

    /// Clears what is over: a finished step, a failure the computer has
    /// recovered from, and the clock on an unmet wish.
    pub fn settle(&mut self, now: Millis) {
        let o = &mut self.observed;
        if let Some(step) = &o.in_progress
            && o.finished(step)
        {
            // The failed version is gone; its failure goes with it.
            if step.kind == StepKind::Restore {
                o.version.previous = None;
                o.failure = None;
            }
            o.in_progress = None;
        }
        let awake = o.wanted_awake(&self.desired, now);
        let serving = matches!(
            o.runtime,
            Some(Seen {
                value: Runtime::Serving,
                ..
            })
        );
        if serving && awake {
            // An update's own failure outlives this: the computer works.
            // Serving for a moment does not undo a kill for lack of memory: a
            // computer that is killed again and again serves each time.
            if o.failure.is_some_and(|f| match f.cause {
                Cause::LauncherUnproven => false,
                Cause::OutOfMemory => now - f.first_at >= deadlines::MEMORY_WINDOW,
                _ => true,
            }) {
                o.failure = None;
            }
            // From here on its work holds it, starting now: the time it took
            // to get here is not time it was used.
            if o.on_wanted_base(&self.desired) && o.wished_at.take().is_some() {
                self.desired.awake_until =
                    self.desired.awake_until.max(now + deadlines::AWAKE_GRACE);
            }
        }
        if !awake || serving {
            o.unmet_since = None;
        } else {
            o.unmet_since.get_or_insert(now);
        }
    }

    /// Applies an intent. `false`: the computer is deleted and stays so.
    pub fn intend(&mut self, intent: &super::Intent, now: Millis) -> bool {
        use super::Intent;
        if self.desired.presence == Presence::Deleted {
            return *intent == Intent::WantDeleted;
        }
        match intent {
            Intent::NeedAwake { .. } | Intent::Retry => {
                // A new wish starts with a clean slate; one that only
                // repeats a wish being worked on does not reset its limits.
                let fresh =
                    !self.observed.wanted_awake(&self.desired, now) || *intent == Intent::Retry;
                self.desired.presence = Presence::Awake;
                self.desired.awake_until =
                    self.desired.awake_until.max(now + deadlines::AWAKE_GRACE);
                if fresh {
                    self.observed.failure = None;
                    self.observed.unmet_since = None;
                    self.observed.wished_at = None;
                }
                self.observed.wished_at.get_or_insert(now);
            }
            Intent::WantAsleep { .. } => self.no_longer_awake(Presence::Asleep),
            Intent::WantArchived => self.no_longer_awake(Presence::Archived),
            Intent::WantDeleted => self.no_longer_awake(Presence::Deleted),
            Intent::WantBase { release } => {
                if self.desired.base.as_ref() != Some(release) {
                    self.observed.wished_at = None;
                }
                self.observed.wished_at.get_or_insert(now);
                self.desired.base = Some(release.clone());
                self.desired.presence = Presence::Awake;
                self.desired.awake_until =
                    self.desired.awake_until.max(now + deadlines::AWAKE_GRACE);
            }
            // Urgency is stored beside the record; it changes no decision
            // here.
            Intent::WantUpdateNow => {}
        }
        self.settle(now);
        true
    }
    fn no_longer_awake(&mut self, presence: Presence) {
        if self.desired.presence != presence {
            self.observed.asked_for(presence);
        }
        self.desired.presence = presence;
        self.observed.wished_at = None;
    }
}

impl Observed {
    /// Something else is wanted than before. Having given up on waking a
    /// computer is no reason not to archive it.
    pub(super) fn asked_for(&mut self, presence: Presence) {
        if presence == Presence::Archived && self.failure.is_some_and(|f| f.given_up) {
            self.failure = None;
            self.unmet_since = None;
        }
    }
    /// Whether the computer is wanted awake at this moment: until its idle
    /// time, and for as long as somebody still waits for it.
    pub fn wanted_awake(&self, desired: &Desired, now: Millis) -> bool {
        desired.presence == Presence::Awake
            && (now < desired.awake_until || self.wished_at.is_some())
    }
    /// Whether it runs on the base that was chosen for it, if one was.
    pub(super) fn on_wanted_base(&self, desired: &Desired) -> bool {
        match (&desired.base, &self.version.base) {
            (Some(wanted), Some(has)) => wanted == has,
            _ => true,
        }
    }
    /// Whether the installed version has been seen serving on this computer.
    pub fn proven_here(&self) -> bool {
        self.version.installed.is_some() && self.version.installed == self.version.proven
    }
    /// Whether `step` got what it was for.
    pub(super) fn finished(&self, step: &InProgress) -> bool {
        let after = step.started_at;
        let machine = self
            .machine
            .filter(|seen| seen.at >= after)
            .map(|seen| seen.value);
        let runtime = self
            .runtime
            .as_ref()
            .filter(|seen| seen.at >= after)
            .map(|seen| &seen.value);
        match step.kind {
            StepKind::Look | StepKind::GiveUp => true,
            StepKind::Create | StepKind::Wake => machine == Some(Machine::Running),
            StepKind::Start | StepKind::Repair => runtime == Some(&Runtime::Serving),
            StepKind::Quiesce => matches!(
                runtime,
                Some(Runtime::Parked | Runtime::NotStarted | Runtime::Exited { .. })
            ),
            StepKind::Sleep => matches!(machine, Some(Machine::Asleep | Machine::Absent)),
            StepKind::PrepareLauncher => self.guest.launcher_proven,
            StepKind::Swap => {
                runtime == Some(&Runtime::Serving) && self.version.installed == step.version
            }
            StepKind::Restore => self.version.installed == step.version,
            StepKind::Capture => self.storage == Storage::Captured,
            StepKind::Remove => machine == Some(Machine::Absent),
        }
    }
}

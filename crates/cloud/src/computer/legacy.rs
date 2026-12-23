//! What the older code knows about a computer, read as this module's desire
//! and facts, and what the older code is doing with it right now. Pure: the
//! rows come from `snapshot.sql`.
use super::{
    cause, holds,
    record::{
        Desired, Failure, GuestAbility, Machine, Millis, Observed, Presence, Record, Runtime, Seen,
        Sha256, Storage, SwapSafety, Version,
    },
    step::{Because, Decision},
    *,
};
use serde_json::Value;

/// One thing done to a computer, in words both sides can be compared in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Doing {
    Nothing,
    Creating,
    Waking,
    Starting,
    Sleeping,
    Updating,
    Repairing,
    /// Onto a new machine, with its files.
    Rebuilding,
    Archiving,
    Removing,
    /// Has to see something first, or waits before the next try.
    Waiting,
    GivingUp,
}
impl Doing {
    pub fn word(self) -> &'static str {
        match self {
            Self::Nothing => "nothing",
            Self::Creating => "creating",
            Self::Waking => "waking",
            Self::Starting => "starting",
            Self::Sleeping => "sleeping",
            Self::Updating => "updating",
            Self::Repairing => "repairing",
            Self::Rebuilding => "rebuilding",
            Self::Archiving => "archiving",
            Self::Removing => "removing",
            Self::Waiting => "waiting",
            Self::GivingUp => "giving-up",
        }
    }
}

/// The rows `snapshot.sql` returns.
#[derive(Clone, Debug, Default)]
pub(super) struct Rows {
    pub workspace: Value,
    pub operation: Value,
    pub jobs: Value,
    pub commands: Value,
    pub launch_at: Option<Millis>,
    pub swapping: Option<String>,
}
impl Reading {
    /// Forgets the wishes that had their chance. Not while something that was
    /// asked for is under way: that wish ends by being met or given up.
    pub fn without_answered(&mut self, answered: Option<Millis>) {
        let o = &mut self.record.observed;
        let resting = matches!(
            self.doing,
            Doing::Nothing | Doing::Sleeping | Doing::Updating
        );
        if let (true, Some(wished), Some(answered)) = (resting, o.wished_at, answered) {
            o.wished_at = self
                .asked_at
                .filter(|asked| *asked > answered)
                .map(|asked| wished.max(answered + 1).min(asked));
        }
    }
}
#[derive(Clone, Debug)]
pub(super) struct Reading {
    pub record: Record,
    pub doing: Doing,
    /// Names the operation the older code is in, so one comparison is made
    /// per operation and not per look.
    pub reference: String,
    /// A message waits for the sleep in progress to end.
    pub wake_after: bool,
    /// When somebody last asked for this computer.
    pub asked_at: Option<Millis>,
    /// The older code put it to sleep by itself, after everybody who asked.
    pub slept_after: Option<Millis>,
    /// The provider took the call of the operation in progress.
    pub effect_accepted: bool,
    /// The call was made, and what came of it is not known.
    pub effect_lost: bool,
    /// Its first start or a restore, which has no operation of its own.
    pub first_start: bool,
    pub jobs_waiting: bool,
    /// The operation in progress itself failed, not one before it.
    pub operation_failed: bool,
    /// A person decides what happens next, and the operation that stopped
    /// still owns the machine.
    pub held: bool,
}

/// The older code's own reasons to sleep a computer. They are its decisions,
/// not anybody's wish, so the controller has to reach them by itself.
fn automatic(command: &str) -> bool {
    [
        "idle:",
        "backstop:",
        "reconcile:",
        "resume-failed:",
        "repair-timeout:",
        "stale:",
    ]
    .iter()
    .any(|prefix| command.starts_with(prefix))
}
fn active(phase: &Value, done: &[&str]) -> bool {
    phase.as_str().is_some_and(|phase| !done.contains(&phase))
}

impl Rows {
    fn config(&self) -> &Value {
        &self.workspace["request_config"]
    }
    fn is(&self, field: &str, words: &[&str]) -> bool {
        self.workspace[field]
            .as_str()
            .is_some_and(|word| words.contains(&word))
    }
    fn job(&self, kind: &str) -> bool {
        self.jobs
            .as_array()
            .is_some_and(|jobs| jobs.iter().any(|job| job["kind"] == kind))
    }
    fn operation_active(&self) -> bool {
        active(&self.operation["phase"], &["paused", "ready"])
    }
    fn rebuilding(&self) -> bool {
        self.config()["rustRecreation"]["operationId"].is_string()
            && active(
                &self.config()["rustRecreation"]["phase"],
                &["ready", "cancelled", "attention-required"],
            )
    }

    pub fn read(&self, idle_ms: Millis, now: Millis) -> Reading {
        let observed = self.observed(now);
        let desired = self.desired(idle_ms, now);
        let mut record = Record {
            generation: self.config()["runtimeGeneration"].as_i64().unwrap_or(1),
            desired,
            observed,
        };
        // Somebody waits for a wake, a first start or a rebuild. Once it
        // serves, only its work holds it, and every such hold ends: a message
        // that is never taken must not renew a wish at each look.
        let serving = matches!(
            record.observed.runtime,
            Some(Seen {
                value: Runtime::Serving,
                ..
            })
        );
        if record.desired.presence == Presence::Awake
            && (!serving || self.rebuilding() || self.repairing())
        {
            record.observed.wished_at = self.wished_at(now);
        }
        let operation_failed = self.operation_error().is_some();
        record.settle(now);
        let doing = self.doing();
        Reading {
            operation_failed,
            doing,
            reference: self.reference(),
            wake_after: self.config()["rustWakeAfterPause"].is_object(),
            asked_at: self.asked_at(),
            slept_after: self.asked_at().filter(|asked| {
                self.operation["action"] == "pause"
                    && self.operation["phase"] == "paused"
                    && automatic(self.operation["command_id"].as_str().unwrap_or(""))
                    && self.operation["created_at"]
                        .as_i64()
                        .is_some_and(|at| *asked <= at)
            }),
            effect_accepted: self.effect() == Some("accepted"),
            effect_lost: self.effect().is_some_and(|state| state != "accepted"),
            first_start: !self.operation_active(),
            held: self.held(),
            jobs_waiting: self.jobs.as_array().is_some_and(|jobs| !jobs.is_empty()),
            record,
        }
    }

    fn held(&self) -> bool {
        let config = self.config();
        let recovery = &config["rustMemoryTransportRecovery"]["operationId"];
        config["rustRecreation"]["phase"] == "attention-required"
            || (recovery.is_string() && *recovery == config["rustLifecycleOperation"]["id"])
    }
    /// How the provider call of the operation in progress stands.
    fn effect(&self) -> Option<&str> {
        let key = match self.operation["action"].as_str()? {
            "resume" => "wake",
            _ => "sleep",
        };
        self.operation["provider_effects"][key]["state"]
            .as_str()
            .filter(|_| self.operation_active())
    }
    fn asked_at(&self) -> Option<Millis> {
        let resumed = (self.operation["action"] == "resume")
            .then(|| self.operation["created_at"].as_i64())
            .flatten();
        self.launch_at
            .max(self.commands["askedAt"].as_i64())
            .max(resumed)
    }
    fn reference(&self) -> String {
        for id in [
            &self.config()["rustRecreation"]["operationId"],
            &self.config()["rustRuntimeRepair"]["operationId"],
        ] {
            if let Some(id) = id.as_str()
                && (self.rebuilding() || self.repairing())
            {
                return id.into();
            }
        }
        match self.operation["operation_id"].as_str() {
            Some(id) => id.into(),
            None => format!(
                "{}:{}",
                self.workspace["state"].as_str().unwrap_or("unknown"),
                self.config()["runtimeGeneration"].as_i64().unwrap_or(1)
            ),
        }
    }
    fn repairing(&self) -> bool {
        active(
            &self.config()["rustRuntimeRepair"]["phase"],
            &["ready", "failed", "attention-required"],
        )
    }

    pub fn doing(&self) -> Doing {
        if self.is("state", &["deleted"]) {
            return Doing::Nothing;
        }
        if self.is("desired_state", &["deleted"]) {
            return Doing::Removing;
        }
        if self.rebuilding() {
            return Doing::Rebuilding;
        }
        if self.repairing() {
            return Doing::Repairing;
        }
        if self.job("workspace-recovery") {
            return Doing::Archiving;
        }
        if self.operation_active() {
            return match (
                self.operation["action"].as_str(),
                self.operation["phase"].as_str(),
            ) {
                (Some("resume"), Some("waking")) => Doing::Waking,
                (Some("resume"), _) => Doing::Starting,
                (Some("pause" | "archive"), _) => Doing::Sleeping,
                _ => Doing::Nothing,
            };
        }
        if self.swapping.is_some() {
            return Doing::Updating;
        }
        if self.is("state", &["queued", "provisioning", "setup"]) {
            return if self.workspace["provider_sandbox_id"].is_string() {
                Doing::Starting
            } else {
                Doing::Creating
            };
        }
        Doing::Nothing
    }

    fn wished_at(&self, now: Millis) -> Option<Millis> {
        let waking = self.operation_active() && self.operation["action"] == "resume";
        [
            self.launch_at,
            waking
                .then(|| self.operation["created_at"].as_i64())
                .flatten(),
            self.commands["queuedAt"].as_i64(),
            // The row does not say when it was asked for; the last change to
            // the computer is the closest.
            (self.rebuilding() || self.repairing())
                .then(|| self.workspace["updated_at"].as_i64().unwrap_or(now)),
            self.is("state", &["queued", "provisioning", "setup"])
                .then(|| self.workspace["created_at"].as_i64())
                .flatten()
                .filter(|_| !self.operation.is_object()),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn desired(&self, idle_ms: Millis, now: Millis) -> Desired {
        let command = self.operation["command_id"].as_str().unwrap_or("");
        let presence = match self.workspace["desired_state"].as_str() {
            Some("deleted") => Presence::Deleted,
            Some("archived") => Presence::Archived,
            // Awake, until its work says otherwise.
            Some("paused") if self.rebuilding() || self.repairing() || automatic(command) => {
                Presence::Awake
            }
            Some("paused") => Presence::Asleep,
            _ => Presence::Awake,
        };
        let awake_until = match holds(&self.work(idle_ms, now), &Limits::with_idle(idle_ms), now) {
            Hold::Until(until, _) => until,
            Hold::None => now,
        };
        Desired {
            presence,
            awake_until,
            keep_until: match self.workspace["machine_delete_due_at"].as_i64() {
                // Its backup was admitted, so its time is over. Admission
                // moves the column, to when it would look again.
                _ if self.job("workspace-recovery") => 0,
                Some(at) => at,
                // Not known: an archive never removes a machine on a guess.
                None if self.is("state", &["archived"]) => Millis::MAX,
                None => 0,
            },
            base: self
                .rebuilding()
                .then(|| {
                    // Recreate without a newer base is a rebuild as well.
                    self.config()["rustRecreation"]["targetReleaseId"]
                        .as_str()
                        .unwrap_or("rebuilt")
                        .to_owned()
                })
                .filter(|_| self.workspace["provider_sandbox_id"].is_string()),
        }
    }
    /// When its last wake was done: it stays up for an idle time after it.
    fn woke_at(&self) -> Option<Millis> {
        (self.operation["action"] == "resume" && self.operation["phase"] == "ready")
            .then(|| self.operation["updated_at"].as_i64())
            .flatten()
    }
    fn work(&self, idle_ms: Millis, now: Millis) -> Work {
        let at = |value: &Value| value.as_i64();
        let background = &self.config()["rustBackgroundWork"];
        // A turn that waited asleep for its answer begins anew with the wake.
        let turn = at(&self.commands["workingFrom"])
            .zip(at(&self.commands["workingAt"]))
            .map(|(started, progress)| Span {
                started: self.woke_at().map_or(started, |woke| started.max(woke)),
                progress,
            });
        // Every heartbeat of a turn also counts as activity of its computer.
        // Past the turn's maximum only what somebody else did counts.
        let too_long =
            turn.is_some_and(|turn| now - turn.started >= Limits::with_idle(idle_ms).turn_max);
        Work {
            last_activity: at(&self.workspace["last_activity_at"])
                .filter(|_| !too_long)
                .max(at(&self.commands["lastAt"]))
                .max(self.launch_at)
                .max(self.woke_at())
                .unwrap_or(0),
            turn,
            background: (at(&background["tasks"]).unwrap_or(0) > 0).then(|| Span {
                started: at(&background["since"]).unwrap_or(0),
                progress: at(&background["progressAt"]).unwrap_or(0),
            }),
            undelivered_since: at(&self.commands["queuedAt"]),
        }
    }

    fn machine(&self) -> Machine {
        if !self.workspace["provider_sandbox_id"].is_string() || self.is("state", &["deleted"]) {
            return Machine::Absent;
        }
        match self.workspace["state"].as_str() {
            Some("paused" | "archived") => Machine::Asleep,
            Some("provisioning")
                if self.operation["action"] == "resume" && self.operation["phase"] == "waking" =>
            {
                Machine::Asleep
            }
            _ => Machine::Running,
        }
    }
    fn runtime(&self, machine: Machine, now: Millis) -> Runtime {
        if self.config()["rustMemoryParked"].is_object() {
            return Runtime::Parked;
        }
        if machine != Machine::Running {
            return Runtime::NotStarted;
        }
        // It renews this credential every few minutes while it reaches us.
        let heard = self.config()["runtimeCredentialExpiresAtMs"]
            .as_i64()
            .is_none_or(|until| until > now);
        match self.workspace["runtime_state"].as_str() {
            Some("online") if heard => Runtime::Serving,
            Some("online") => Runtime::Unreachable,
            Some("starting" | "launching") => Runtime::Starting,
            _ => Runtime::NotStarted,
        }
    }
    pub fn storage(&self) -> Storage {
        let config = self.config();
        // A machine is retired only after its archive was verified.
        if matches!(
            config["recoveryArchive"]["phase"].as_str(),
            Some("retiring" | "retired" | "restoring")
        ) {
            Storage::Captured
        } else if config["rustStorageEnrollment"].is_object() {
            Storage::Enrolled
        } else {
            Storage::NotEnrolled
        }
    }
    fn observed(&self, now: Millis) -> Observed {
        let machine = self.machine();
        let config = self.config();
        let sha = |value: &Value| {
            value
                .as_str()
                .and_then(|text| Sha256::try_from(text.to_owned()).ok())
        };
        let installed = sha(&config["runtimeRelease"]["sha256"])
            .or_else(|| sha(&config["initialRuntimeBootstrap"]["runtimeSha256"]));
        let next = self
            .swapping
            .clone()
            .and_then(|text| Sha256::try_from(text).ok());
        let runtime = self.runtime(machine, now);
        Observed {
            machine: Some(Seen {
                value: machine,
                at: now,
            }),
            version: Version {
                base: self.workspace["managed_release_id"]
                    .as_str()
                    .map(str::to_owned),
                installed,
                proven: installed.filter(|_| runtime == Runtime::Serving),
                previous: sha(&config["runtimeRelease"]["previousSha256"]),
                staged: next,
                target: next,
            },
            runtime: Some(Seen {
                value: runtime,
                at: now,
            }),
            guest: GuestAbility {
                // It is swapping, so its launcher was found good enough.
                launcher_proven: next.is_some(),
                memory_sleep: config["rustMemorySleepVersion"] == 1,
            },
            storage: self.storage(),
            storage_at: Some(now),
            swap_safe: if self.commands["workingAt"].is_i64() {
                SwapSafety::Busy
            } else {
                SwapSafety::Safe
            },
            failure: self.gave_up().or_else(|| self.operation_error()),
            ..Observed::default()
        }
    }
    /// The older code stopped trying to bring it up, and nobody has asked for
    /// it since. Whoever looks next must not begin all over.
    fn gave_up(&self) -> Option<Failure> {
        let config = self.config();
        let failure = &config["rustResumeFailure"];
        if !failure["pauseOperationId"].is_string()
            || failure["pauseOperationId"] != config["rustLifecycleOperation"]["id"]
        {
            return None;
        }
        let at = failure["at"].as_i64()?;
        if self.asked_at().is_some_and(|asked| asked > at) {
            return None;
        }
        Some(Failure {
            cause: cause::of_legacy(failure["code"].as_str().unwrap_or("")),
            count: 1,
            first_at: at,
            at,
            repaired: false,
            given_up: true,
        })
    }
    /// The last error of the operation in progress, as a cause.
    fn operation_error(&self) -> Option<Failure> {
        let job = self
            .jobs
            .as_array()?
            .iter()
            .rev()
            .find(|job| job["error"].is_string())?;
        Some(Failure {
            cause: cause::of_legacy(job["error"].as_str()?),
            count: job["attempts"].as_u64().unwrap_or(1).clamp(1, 1_000) as u32,
            first_at: job["createdAt"].as_i64()?,
            at: job["updatedAt"].as_i64()?,
            repaired: false,
            given_up: false,
        })
    }
}

/// What a decision amounts to.
pub(super) fn meaning(decision: &Decision) -> Doing {
    let rebuilding = decision.because == Because::NewBase;
    match (&decision.step, decision.because) {
        (None, Because::Met) => Doing::Nothing,
        (Some(Step::Look(_)) | None, Because::Wanted(Presence::Awake)) => Doing::Starting,
        (Some(Step::Look(_)) | None, _) => Doing::Waiting,
        (Some(Step::GiveUp { .. }), _) => Doing::GivingUp,
        _ if rebuilding => Doing::Rebuilding,
        (Some(Step::Create { .. }), _) => Doing::Creating,
        (Some(Step::Wake), _) => Doing::Waking,
        (Some(Step::Start { .. } | Step::Restore { .. }), _) => Doing::Starting,
        (Some(Step::Quiesce { .. } | Step::Sleep { .. }), _) => Doing::Sleeping,
        (Some(Step::PrepareLauncher | Step::Swap { .. }), _) => Doing::Updating,
        (Some(Step::Repair), _) => Doing::Repairing,
        (Some(Step::Capture), _) => Doing::Archiving,
        (Some(Step::Remove), Because::Wanted(Presence::Archived)) => Doing::Archiving,
        (Some(Step::Remove), _) => Doing::Removing,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Same,
    /// They differ, and the design says they should.
    Expected,
    Different,
}
impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::Expected => "expected",
            Self::Different => "different",
        }
    }
}
/// Compares what the older code is doing with what the controller would.
pub(super) fn compare(reading: &Reading, decision: &Decision) -> (Doing, Verdict) {
    let mut would = meaning(decision);
    let legacy = reading.doing;
    // Archiving here includes its sleep; in the older code that is a step of
    // its own.
    if legacy == Doing::Sleeping
        && reading.record.desired.presence == Presence::Archived
        && would == Doing::Archiving
    {
        would = Doing::Sleeping;
    }
    let version = &reading.record.observed.version;
    let verdict = match (legacy, would) {
        _ if legacy == would => Verdict::Same,
        // Both are in it; this one waits before its next try.
        (_, Doing::Waiting) if legacy != Doing::Nothing => Verdict::Same,
        // A repair stops the runtime and starts it again. The older code only
        // makes one that a person asked for; the controller sees it through
        // and has no wish of its own for it.
        (Doing::Repairing, Doing::Sleeping | Doing::Starting | Doing::Nothing) => Verdict::Same,
        // Between its machines, a rebuild wants a new one.
        (Doing::Rebuilding, Doing::Creating) => Verdict::Same,
        // The swap is made. The older code keeps its lease until the new
        // version has proven itself; there is nothing left to begin.
        (Doing::Updating, Doing::Nothing) if version.target == version.installed => Verdict::Same,
        // A message came during the sleep. The older code remembers it in a
        // marker; here the computer is simply wanted awake.
        (Doing::Sleeping, _) if reading.wake_after => Verdict::Expected,
        // This one stops trying after ten minutes, whatever went wrong.
        (Doing::Waking | Doing::Starting | Doing::Creating, Doing::Sleeping | Doing::GivingUp)
            if matches!(decision.because, Because::Failed(_)) =>
        {
            Verdict::Expected
        }
        _ => Verdict::Different,
    };
    (would, verdict)
}

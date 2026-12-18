//! Whether this conversation's cloud computer is up, waking, asleep or
//! reconnecting, and what to do next. Events go in: the account check, the
//! computer's connection status, its tools' connection, sleep results,
//! timers and wake requests. One availability value and the commands to
//! issue come out; the conversation runs them against the cloud RPC streams
//! (`CLOUD_ENVIRONMENT`, `CLOUD_PAUSE`) and a clock.
//!
//! Facts the machine does not own (the computer's row, the computer menu's
//! operations, the attached tools) are read afresh with every event.
pub(super) use crate::state::connection_health::Notice;
use crate::state::connection_health::{ConnectionHealth, Fault, Observation};
use crate::state::{Access, CloudAvailability, Controls, Ended, Lifecycle, Tools, woke_on_its_own};
use gpui::SharedString;
use serde_json::Value;
use std::time::{Duration, Instant};

/// The tools' connection attached to the conversation's state, if any.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Link {
    #[default]
    None,
    Connected,
    /// Attached and reconnecting.
    Down,
    /// Attached, and ended for good (the runtime was replaced).
    Stopped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Facts {
    /// The computer's row.
    pub row: Lifecycle,
    /// The computer menu leaves its execution controls enabled: no action
    /// awaits a retry and no repair or recreation is running.
    pub controls: bool,
    /// A sleep or a computer action call is in flight.
    pub operation: bool,
    pub link: Link,
}

/// What asked for the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wake {
    /// A file tab that cannot read its file yet: a running computer only
    /// needs its tools connected.
    File,
    /// A message's files, which go straight to the computer.
    Upload,
    /// Desktop on a sleeping computer.
    Desktop,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Event<'a> {
    /// The signed-in account owns the computer.
    Authorized,
    Revoked,
    /// The computer's row changed.
    Row,
    /// The conversation's state changed (its attached tools, perhaps).
    Observed,
    /// Saved history was applied.
    HistoryApplied,
    /// A durable message was admitted: a retired attachment is replaced.
    ForegroundAdmitted,
    /// Something needs the tools on a running computer (SSH).
    OpenTools,
    Environment {
        status: &'a Value,
        interactive: bool,
    },
    /// The environment watch could not open.
    EnvironmentUnavailable {
        interactive: bool,
    },
    EnvironmentEnded {
        interactive: bool,
    },
    ConnectFinished {
        connected: bool,
    },
    /// The attached connection cannot retry: open a new one.
    LinkStopped,
    /// Watch the computer again after its watch could not open.
    RetryDue,
    /// The strip's Reconnect: the same retry the controller's timer runs.
    Reconnect,
    Wake(Wake),
    /// The computer menu's sleep or wake.
    ToggleSleep,
    /// Put the computer to sleep (confirmed).
    Sleep,
    SleepFinished {
        ok: bool,
    },
    /// The computer's runtime is being restarted, recreated or updated.
    Restarting,
    Deleting,
    /// The runtime behind the conversation changed; any connection being
    /// opened is for the old one.
    RuntimeReplaced,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Command {
    /// Watch the computer's connection status afresh, asking it to resume
    /// when `interactive`.
    Watch { interactive: bool },
    /// Open the computer's tools.
    Connect,
    /// Read the computer's row again.
    ReadRow,
    /// Ask the attached connection to retry now; `LinkStopped` if it can't.
    RetryLink,
    /// Ask the controller's connection to try again now (`CLOUD_ENVIRONMENT_RETRY`):
    /// the one retry, owned by the controller. Resumes compute when
    /// `interactive`.
    Retry { interactive: bool },
    /// Drop the attached tools.
    Detach,
    /// `RetryDue` after the delay (sooner when this machine wakes). Only a
    /// watch that could not open is retried here: nothing else is.
    RetryAfter(Duration),
    /// Ask for the sleep to be confirmed.
    AskSleep,
    /// Call `CLOUD_PAUSE`, then `SleepFinished`.
    Pause,
}

/// The connection status the environment watch last reported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Environment {
    #[default]
    Waiting,
    Starting,
    Ready,
    /// The controller is retrying on its own timer.
    Reconnecting,
    Paused,
}

/// A watch that could not open (the controller itself did not answer) is
/// opened again after this long.
const WATCH_RETRY: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Machine {
    access: Access,
    environment: Environment,
    watching: bool,
    connecting: bool,
    /// A watch that could not open waits to be opened again.
    retry_pending: bool,
    /// The controller's connection was ready once: a later wait for it is a
    /// reconnect, not a start.
    ever_ready: bool,
    /// Opening the tools failed on a ready connection; the controller was
    /// asked to replace it.
    connect_failed: bool,
    /// The typed reason the controller stopped trying, if it did.
    stop: Option<SharedString>,
    /// The conversation ended (its computer deleted or its chat archived):
    /// terminal. Nothing is watched, connected or retried again.
    ended: Option<Ended>,
    /// Which side the controller last said was down.
    fault: Fault,
    /// The one connection-health value every surface of this chat reads.
    health: ConnectionHealth,
    /// A wake asked for while a sleep or computer action was running.
    wake_after_sleep: bool,
    /// The user asked a sleeping computer to wake: it shows as waking until
    /// its row says it is no longer asleep, or the wake fails.
    waking: bool,
    /// A file tab asked for the computer before the account was confirmed.
    wake_after_authorize: bool,
    failure: Option<SharedString>,
    facts: Facts,
    commands: Vec<Command>,
}

impl Machine {
    pub(super) fn handle(&mut self, event: Event, facts: Facts, now: Instant) -> Vec<Command> {
        self.facts = facts;
        if let Some(ended) = Ended::of_lifecycle(facts.row) {
            self.end(ended);
        }
        // An ended conversation's computer is not woken, slept or watched
        // again, whoever asks.
        if let Some(ended) = self.ended
            && matches!(
                event,
                Event::Wake(_)
                    | Event::ToggleSleep
                    | Event::Sleep
                    | Event::EnvironmentUnavailable { .. }
                    | Event::RetryDue
                    | Event::OpenTools
            )
        {
            if matches!(event, Event::Wake(_)) {
                self.failure = Some(ended.text().into());
            }
            self.track_health(now);
            return std::mem::take(&mut self.commands);
        }
        match event {
            Event::Authorized => {
                if self.access != Access::Owner {
                    self.access = Access::Owner;
                    self.watch(false);
                    if std::mem::take(&mut self.wake_after_authorize) {
                        self.wake_file();
                    }
                }
            }
            Event::Revoked => {
                self.access = Access::Revoked;
                self.waking = false;
                self.watching = false;
                self.connecting = false;
                self.retry_pending = false;
                self.connect_failed = false;
            }
            Event::Row => {
                if !self.facts.row.sleeping() {
                    self.waking = false;
                }
                if self.facts.row.sleeping() && (self.connecting || self.facts.link != Link::None) {
                    self.detach();
                }
                // The computer woke without this chat asking (a send's wake
                // on the server): a watch that read it asleep waits for an
                // explicit retry and one that ended reads nothing, so look
                // again or the tools never open.
                let stopped = !self.watching || self.environment == Environment::Paused;
                if woke_on_its_own(self.facts.row, stopped) && !self.retry_pending {
                    self.retry(false);
                }
            }
            Event::Observed => {
                // The tools' connection ended for good (the runtime updated
                // in place, so its identity changed): open a new one rather
                // than leave the tools disconnected.
                if self.owner() && !self.connecting && self.facts.link == Link::Stopped {
                    self.detach();
                    self.retry(false);
                }
            }
            Event::HistoryApplied => {
                if self.owner()
                    && !self.facts.row.sleeping()
                    && self.environment == Environment::Ready
                {
                    self.connect();
                }
            }
            Event::ForegroundAdmitted => {
                if self.owner() && !self.value().ready() {
                    self.detach();
                    self.watch(false);
                }
            }
            Event::OpenTools => self.connect(),
            Event::Environment {
                status,
                interactive,
            } => self.environment(status, interactive),
            Event::EnvironmentUnavailable { interactive } => {
                self.watching = false;
                if interactive {
                    self.fail("Couldn't reach the computer.");
                }
                // The controller did not answer: no connection exists to
                // retry, so the watch itself is opened again.
                if self.owner() && !self.retry_pending {
                    self.retry_pending = true;
                    self.commands.push(Command::RetryAfter(WATCH_RETRY));
                }
            }
            Event::EnvironmentEnded { interactive } => {
                self.watching = false;
                // A wake whose status stream ends before the tools connect
                // (or start connecting) did not bring the computer up.
                if interactive && self.facts.link == Link::None && !self.connecting {
                    self.fail("Couldn't reach the computer.");
                }
            }
            Event::ConnectFinished { connected } => {
                self.connecting = false;
                if self.owner() {
                    self.connect_failed = !connected;
                    if !connected {
                        // The controller's connection said ready but could
                        // not be used: it replaces it on its own backoff,
                        // and its next ready status connects again.
                        self.retry(false);
                    }
                }
            }
            Event::LinkStopped => {
                self.detach();
                self.connect();
            }
            Event::RetryDue => {
                self.retry_pending = false;
                self.retry(false);
            }
            Event::Reconnect => {
                self.retry_pending = false;
                self.failure = None;
                self.retry(false);
            }
            Event::Wake(wake) => {
                self.failure = None;
                match wake {
                    Wake::File => self.wake_file(),
                    Wake::Upload if self.value().ready() => {}
                    // A sleep in progress would drop the wake; it starts once
                    // the sleep ends.
                    Wake::Upload if self.facts.operation => self.wake_after_sleep = true,
                    Wake::Upload | Wake::Desktop => self.watch(true),
                }
            }
            Event::ToggleSleep => {
                if !self.owner() || !self.facts.controls {
                    return Vec::new();
                }
                let value = self.value();
                if value.sleeping() {
                    self.waking = true;
                    if self.facts.operation {
                        // Still going to sleep: the wake starts once it is
                        // asleep, rather than being dropped.
                        self.wake_after_sleep = true;
                    } else {
                        self.failure = None;
                        self.watch(true);
                    }
                } else if !self.facts.operation {
                    if value.ready() {
                        self.commands.push(Command::AskSleep);
                    } else {
                        self.watch(false);
                    }
                }
            }
            Event::Sleep => {
                if self.owner() && !self.facts.operation && self.facts.controls {
                    self.waking = false;
                    self.watching = false;
                    self.detach();
                    // A sleeping computer is not reconnected; waking it
                    // starts afresh.
                    self.retry_pending = false;
                    self.connect_failed = false;
                    self.ever_ready = false;
                    self.environment = Environment::Waiting;
                    self.commands.push(Command::Pause);
                }
            }
            Event::SleepFinished { ok } => {
                let wake = std::mem::take(&mut self.wake_after_sleep);
                // A wake asked for during the sleep still happens; a sleep
                // that failed leaves the computer watched either way.
                if wake || !ok {
                    self.watch(wake);
                }
            }
            Event::Restarting => {
                self.environment = Environment::Waiting;
                self.connecting = false;
                self.watch(false);
            }
            Event::Deleting => {
                self.environment = Environment::Waiting;
                self.end(Ended::Deleted);
            }
            Event::RuntimeReplaced => self.connecting = false,
        }
        self.track_health(now);
        std::mem::take(&mut self.commands)
    }

    /// Feed what the connection is doing now to its health.
    fn track_health(&mut self, now: Instant) {
        let observation = self.observation(self.facts);
        self.health.observe(observation, now);
    }
    /// When the strip may next change with no new event; the conversation
    /// repaints then.
    pub(super) fn next_change(&self, now: Instant) -> Option<Instant> {
        self.health.next_change(now)
    }
    /// What the connection is doing, as its health reads it. Asleep, paused
    /// or another account's has nothing to report: its own state says so.
    fn observation(&self, facts: Facts) -> Observation {
        if let Some(ended) = self.ended {
            return Observation::Ended(ended);
        }
        if !self.owner() || facts.row.sleeping() || self.environment == Environment::Paused {
            return Observation::Healthy;
        }
        if let Some(stop) = &self.stop {
            return Observation::GaveUp(stop.clone());
        }
        if !self.ever_ready
            || (facts.link == Link::Connected && self.environment == Environment::Ready)
        {
            return Observation::Healthy;
        }
        if self.environment != Environment::Ready {
            Observation::Retrying(self.fault)
        } else if facts.link == Link::Down || self.connect_failed {
            // The connection to Zuse cloud is up; the computer's side is not.
            Observation::Retrying(Fault::Computer)
        } else {
            Observation::Healthy
        }
    }
    /// What the strip (and the header and computer menu) say, if anything:
    /// a typed stop at once, a retry only once it has lasted. Never shown on
    /// a sleeping computer (its own state says so) or for another account's.
    pub(super) fn notice(&self, facts: Facts, now: Instant) -> Option<Notice> {
        if !self.owner() {
            return None;
        }
        if let Some(ended) = self.ended {
            return Some(Notice::Ended(ended));
        }
        if facts.row.sleeping() {
            return None;
        }
        self.health.notice(now)
    }
    /// Why the conversation ended, once it has: the shell closes it.
    pub(super) fn ended(&self) -> Option<Ended> {
        self.ended
    }
    /// The conversation ended: stop everything that would reach its
    /// computer. Terminal, so a later status, Reconnect or wake changes
    /// nothing.
    fn end(&mut self, ended: Ended) {
        if self
            .ended
            .is_some_and(|known| known != Ended::Archived || ended == Ended::Archived)
        {
            return;
        }
        self.ended = Some(ended);
        self.stop = None;
        self.waking = false;
        self.watching = false;
        self.retry_pending = false;
        self.wake_after_sleep = false;
        self.wake_after_authorize = false;
        if self.connecting || self.facts.link != Link::None {
            self.detach();
        }
    }

    pub(super) fn value_with(&self, facts: Facts) -> CloudAvailability {
        let lifecycle = if self.environment == Environment::Paused && !facts.row.sleeping() {
            Lifecycle::Asleep
        } else {
            facts.row
        };
        let ready = self.access == Access::Owner && self.environment == Environment::Ready;
        let tools = match facts.link {
            Link::Connected if ready => Tools::Connected,
            Link::None if self.connecting => Tools::Connecting,
            Link::None if ready => Tools::Detached,
            Link::None => Tools::Unreachable,
            _ => Tools::Connecting,
        };
        let controls = if !facts.controls {
            Controls::Locked
        } else if facts.operation {
            Controls::Busy
        } else {
            Controls::Free
        };
        CloudAvailability {
            access: self.access,
            lifecycle,
            waking: self.waking && lifecycle.sleeping(),
            tools,
            controls,
            failure: self.failure.clone(),
        }
    }
    fn value(&self) -> CloudAvailability {
        self.value_with(self.facts)
    }

    pub(super) fn owner(&self) -> bool {
        self.access == Access::Owner
    }
    pub(super) fn revoked(&self) -> bool {
        self.access == Access::Revoked
    }
    /// The environment watch should stay open.
    pub(super) fn watching(&self) -> bool {
        self.watching
    }
    /// The tools are being opened.
    pub(super) fn connecting(&self) -> bool {
        self.connecting
    }
    pub(super) fn retry_pending(&self) -> bool {
        self.retry_pending
    }

    fn environment(&mut self, status: &Value, interactive: bool) {
        if let Some(ended) = Ended::of_status(status) {
            self.end(ended);
        }
        if self.ended.is_some() {
            return;
        }
        let state = status["state"].as_str();
        // A wait for the computer ends at a status that will not become
        // ready on its own: a failed start, or a blocked connection
        // (retired, refused, or out of retries).
        if interactive {
            match state {
                Some("failed" | "error") => self.fail("The computer couldn't start."),
                Some("blocked") => {
                    let message = status["message"]
                        .as_str()
                        .filter(|message| !message.is_empty())
                        .unwrap_or("Couldn't reach the computer.");
                    self.fail(message.to_owned());
                }
                _ => {}
            }
        }
        let ready = state == Some("ready");
        self.fault = Fault::of_status(status);
        // The connection came back on its own (a network change): try the
        // tools now rather than wait out the backoff.
        if ready && self.environment != Environment::Ready {
            self.retry_pending = false;
        }
        // A connection that settles asleep or stopped is not waking anymore,
        // whichever watch asked.
        if matches!(state, Some("paused" | "blocked" | "failed" | "error")) {
            self.waking = false;
        }
        // Retired transport says blocked, not paused: only the row and a
        // paused status put the computer to sleep.
        // A typed stop (or, from an older controller, a refusal) is shown as
        // is; a sleep is the computer's own state, never the strip.
        let stopped = status.get("reason").is_some_and(|reason| !reason.is_null())
            || matches!(state, Some("blocked" | "failed" | "error"));
        self.stop = (stopped && state != Some("paused")).then(|| {
            status["message"]
                .as_str()
                .filter(|message| !message.is_empty())
                .unwrap_or("Couldn't reach the computer.")
                .to_owned()
                .into()
        });
        if ready {
            self.ever_ready = true;
            self.connect_failed = false;
        }
        let before = std::mem::replace(
            &mut self.environment,
            match state {
                Some("ready") => Environment::Ready,
                Some("starting") => Environment::Starting,
                Some("paused") => Environment::Paused,
                Some("reconnecting" | "connecting") => Environment::Reconnecting,
                _ => Environment::Waiting,
            },
        );
        // The computer is resuming or up while its row still says asleep.
        // Account events may be off, so nothing else reads the row again:
        // without this the chat shows "Sleeping" and never connects.
        if self.facts.row.sleeping()
            && self.environment != before
            && matches!(self.environment, Environment::Starting | Environment::Ready)
        {
            self.commands.push(Command::ReadRow);
        }
        if ready && !self.facts.row.sleeping() {
            // The status turns ready only once the server reads the computer
            // as ready. A row that still says otherwise (a wake's
            // "resuming") is older.
            if !self.facts.row.up() {
                self.commands.push(Command::ReadRow);
            }
            self.connect();
        }
    }

    /// Bring the tools up for a file tab. A running computer whose
    /// connection is ready only needs them attached; anything else takes the
    /// same wake a message's files take. A request that cannot start says
    /// why, so the tab offers a retry instead of waiting.
    fn wake_file(&mut self) {
        if self.facts.link != Link::None {
            return;
        }
        if self.owner()
            && !self.facts.operation
            && !self.facts.row.sleeping()
            && self.environment == Environment::Ready
        {
            self.retry_pending = false;
            self.connect();
        } else if self.revoked() {
            self.fail("This computer belongs to another account.");
        } else if !self.owner() {
            self.wake_after_authorize = true;
        } else if self.facts.operation {
            self.wake_after_sleep = true;
        } else if !self.facts.controls {
            self.fail("The computer can't be woken right now.");
        } else {
            self.watch(true);
        }
    }

    fn watch(&mut self, interactive: bool) {
        if self.ended.is_some()
            || !self.owner()
            || interactive && (self.facts.operation || !self.facts.controls)
        {
            return;
        }
        self.watching = true;
        self.commands.push(Command::Watch { interactive });
    }

    /// A pending backoff wait is honored; its timer, Reconnect, a file tab
    /// asking for the computer, or the connection coming back clear it.
    fn connect(&mut self) {
        if self.ended.is_some() || !self.owner() || self.connecting || self.retry_pending {
            return;
        }
        match self.facts.link {
            Link::Connected => return,
            Link::Down => {
                self.commands.push(Command::RetryLink);
                return;
            }
            // That connection ended for good: a new one is opened instead.
            Link::Stopped => self.detach(),
            Link::None => {}
        }
        self.connecting = true;
        self.commands.push(Command::Connect);
    }

    fn detach(&mut self) {
        self.connecting = false;
        self.facts.link = Link::None;
        self.commands.push(Command::Detach);
    }

    /// Try the tools again: the controller's connection retries now (the
    /// same retry its timer runs), and its ready status then opens the
    /// tools. A computer not watched yet is watched, which starts one.
    /// Never resumes a sleeping computer.
    fn retry(&mut self, interactive: bool) {
        if self.ended.is_some()
            || !self.owner()
            || self.connecting
            || self.facts.row.sleeping()
            || self.facts.link == Link::Connected && !self.connect_failed
        {
            return;
        }
        if self.facts.operation {
            return;
        }
        if self.watching {
            self.commands.push(Command::Retry { interactive });
        } else {
            self.watch(interactive);
        }
    }

    fn fail(&mut self, message: impl Into<SharedString>) {
        self.waking = false;
        self.failure = Some(message.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn facts(row: &str) -> Facts {
        Facts {
            row: Lifecycle::of_row(&json!({"state": row})),
            controls: true,
            operation: false,
            link: Link::None,
        }
    }
    fn owner() -> Machine {
        let mut machine = Machine::default();
        assert_eq!(
            machine.handle(Event::Authorized, facts("ready"), Instant::now()),
            vec![Command::Watch { interactive: false }]
        );
        machine
    }
    fn environment(machine: &mut Machine, state: &str, facts: Facts) -> Vec<Command> {
        machine.handle(
            Event::Environment {
                status: &json!({"state": state}),
                interactive: false,
            },
            facts,
            Instant::now(),
        )
    }

    /// (row, connection status, attached tools, operation in flight, request)
    /// → (availability, commands). Each row is a branch a surface used to
    /// decide on its own.
    #[test]
    fn requests_follow_the_computer_state() {
        struct Case {
            name: &'static str,
            row: &'static str,
            environment: Option<&'static str>,
            link: Link,
            operation: bool,
            wake: Wake,
            commands: Vec<Command>,
            online: bool,
        }
        let cases = [
            Case {
                name: "a sleeping computer's file request wakes it",
                row: "paused",
                environment: None,
                link: Link::None,
                operation: false,
                wake: Wake::File,
                commands: vec![Command::Watch { interactive: true }],
                online: false,
            },
            Case {
                // 556634a8: the tab used to wait on a wake that never came.
                name: "a running computer's file request connects without waking",
                row: "ready",
                environment: Some("ready"),
                link: Link::None,
                operation: false,
                wake: Wake::File,
                commands: vec![Command::Connect],
                online: true,
            },
            Case {
                name: "a file request with tools attached asks for nothing",
                row: "ready",
                environment: Some("ready"),
                link: Link::Down,
                operation: false,
                wake: Wake::File,
                commands: vec![],
                online: true,
            },
            Case {
                name: "a wake during a sleep waits for the sleep to end",
                row: "ready",
                environment: None,
                link: Link::None,
                operation: true,
                wake: Wake::File,
                commands: vec![],
                online: true,
            },
            Case {
                name: "an upload on a connected computer asks for nothing",
                row: "ready",
                environment: Some("ready"),
                link: Link::Connected,
                operation: false,
                wake: Wake::Upload,
                commands: vec![],
                online: true,
            },
            Case {
                name: "an upload on a sleeping computer wakes it",
                row: "paused",
                environment: Some("paused"),
                link: Link::None,
                operation: false,
                wake: Wake::Upload,
                commands: vec![Command::Watch { interactive: true }],
                online: false,
            },
            Case {
                name: "Desktop on a sleeping computer wakes it",
                row: "paused",
                environment: None,
                link: Link::None,
                operation: false,
                wake: Wake::Desktop,
                commands: vec![Command::Watch { interactive: true }],
                online: false,
            },
        ];
        for case in cases {
            let mut machine = owner();
            let mut facts = facts(case.row);
            if let Some(state) = case.environment {
                environment(&mut machine, state, facts);
                // Whatever the status opened has finished (and perhaps
                // closed since).
                machine.handle(
                    Event::ConnectFinished { connected: true },
                    facts,
                    Instant::now(),
                );
            }
            facts.link = case.link;
            facts.operation = case.operation;
            let commands = machine.handle(Event::Wake(case.wake), facts, Instant::now());
            assert_eq!(commands, case.commands, "{}", case.name);
            assert_eq!(
                machine.value_with(facts).online(),
                case.online,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn a_wake_asked_for_during_a_sleep_starts_when_the_sleep_ends() {
        let mut machine = owner();
        let mut running = facts("ready");
        environment(&mut machine, "ready", running);
        running.link = Link::Connected;
        assert_eq!(
            machine.handle(Event::Sleep, running, Instant::now()),
            vec![Command::Detach, Command::Pause]
        );
        assert!(!machine.watching(), "a sleeping computer is not watched");
        let mut sleeping = facts("ready");
        sleeping.operation = true;
        assert_eq!(
            machine.handle(Event::Wake(Wake::File), sleeping, Instant::now()),
            vec![],
            "queued until the sleep ends"
        );
        let asleep = facts("paused");
        assert_eq!(
            machine.handle(Event::SleepFinished { ok: true }, asleep, Instant::now()),
            vec![Command::Watch { interactive: true }]
        );
        // Without a queued wake, a finished sleep asks for nothing.
        assert_eq!(
            machine.handle(Event::SleepFinished { ok: true }, asleep, Instant::now()),
            vec![]
        );
    }

    #[test]
    fn another_accounts_computer_reports_why_it_cannot_wake() {
        let mut machine = owner();
        machine.handle(Event::Revoked, Facts::default(), Instant::now());
        let commands = machine.handle(Event::Wake(Wake::File), facts("ready"), Instant::now());
        assert_eq!(commands, vec![]);
        let value = machine.value_with(facts("ready"));
        assert_eq!(
            value.failure.as_deref(),
            Some("This computer belongs to another account.")
        );
        assert!(!value.online(), "another account's computer is grey");
    }

    /// 353d0517: a file tab opened before the account check still wakes the
    /// computer once the account is confirmed.
    #[test]
    fn a_file_request_before_the_account_check_wakes_after_it() {
        let mut machine = Machine::default();
        let asleep = facts("paused");
        assert_eq!(
            machine.handle(Event::Wake(Wake::File), asleep, Instant::now()),
            vec![]
        );
        assert_eq!(
            machine.handle(Event::Authorized, asleep, Instant::now()),
            vec![
                Command::Watch { interactive: false },
                Command::Watch { interactive: true }
            ]
        );
    }

    /// A wake whose status stream can't open, or ends before the tools
    /// connect, did not bring the computer up.
    #[test]
    fn a_wake_that_never_reaches_the_computer_says_so() {
        let asleep = facts("paused");
        let mut machine = owner();
        machine.handle(Event::Wake(Wake::File), asleep, Instant::now());
        machine.handle(
            Event::EnvironmentUnavailable { interactive: true },
            asleep,
            Instant::now(),
        );
        assert_eq!(
            machine.value_with(asleep).failure.as_deref(),
            Some("Couldn't reach the computer.")
        );
        assert!(machine.retry_pending(), "watched again after a backoff");

        let mut machine = owner();
        machine.handle(Event::Wake(Wake::File), asleep, Instant::now());
        machine.handle(
            Event::EnvironmentEnded { interactive: true },
            asleep,
            Instant::now(),
        );
        assert_eq!(
            machine.value_with(asleep).failure.as_deref(),
            Some("Couldn't reach the computer.")
        );
        // A passive watch ending says nothing.
        let mut machine = owner();
        machine.handle(
            Event::EnvironmentEnded { interactive: false },
            asleep,
            Instant::now(),
        );
        assert_eq!(machine.value_with(asleep).failure, None);
    }

    /// REGRESSION GUARD (2026-12-17): deleting a cloud Zapper fenced its
    /// computer (4101), the controller read the row as gone and the chat
    /// showed "Unarchive this thread before connecting." with Reconnect.
    /// A deleted or archived computer now ends the conversation: one quiet
    /// line, no Reconnect, and nothing is retried, watched or woken again.
    #[test]
    fn a_deleted_or_archived_computer_ends_without_reconnect() {
        use zuse_engine::cloud::environment::{ARCHIVED_MESSAGE, DELETED_MESSAGE};
        let start = Instant::now();
        let ready = facts("ready");
        let mut connected = ready;
        connected.link = Link::Connected;
        for (stop, ended) in [
            (
                json!({"state":"blocked","epoch":2,"reason":"deleted","message":DELETED_MESSAGE}),
                Ended::Deleted,
            ),
            (
                json!({"state":"blocked","epoch":2,"reason":"archived","message":ARCHIVED_MESSAGE}),
                Ended::Archived,
            ),
            // A controller from before the `deleted` reason.
            (
                json!({"state":"blocked","epoch":2,"message":ARCHIVED_MESSAGE}),
                Ended::Archived,
            ),
        ] {
            let mut machine = owner();
            environment(&mut machine, "ready", ready);
            machine.handle(Event::ConnectFinished { connected: true }, connected, start);
            // The gateway fences the computer (4101): the tools drop and the
            // controller reconnects, which reads the row as gone.
            let mut down = ready;
            down.link = Link::Down;
            status(
                &mut machine,
                json!({"state":"reconnecting","fault":"cloud"}),
                down,
                start,
            );
            let commands = status(&mut machine, stop.clone(), down, start);
            assert_eq!(commands, vec![Command::Detach], "{stop}");
            assert_eq!(machine.ended(), Some(ended), "{stop}");
            let notice = machine.notice(ready, start).unwrap();
            assert_eq!(notice, Notice::Ended(ended), "{stop}");
            assert!(!notice.offers_reconnect(), "{stop}");
            assert!(!notice.text().contains("Unarchive"), "{stop}");
            assert!(!machine.watching(), "{stop}");
            for event in [
                Event::Reconnect,
                Event::RetryDue,
                Event::Wake(Wake::Desktop),
                Event::ToggleSleep,
                Event::Row,
                Event::EnvironmentUnavailable { interactive: false },
            ] {
                assert_eq!(
                    machine.handle(event, ready, start + Duration::from_secs(60)),
                    vec![],
                    "{stop}: {event:?}"
                );
            }
            // A later ready status (a stale stream) changes nothing.
            assert_eq!(
                status(
                    &mut machine,
                    json!({"state":"ready","epoch":3}),
                    ready,
                    start
                ),
                vec![]
            );
            assert_eq!(
                machine.notice(ready, start + Duration::from_secs(600)),
                Some(Notice::Ended(ended))
            );
        }
        // The row alone (read on the computer menu's delete) ends it too.
        let mut machine = owner();
        let deleting = facts("deleting");
        assert_eq!(machine.handle(Event::Row, deleting, start), vec![]);
        assert_eq!(machine.ended(), Some(Ended::Deleted));
        assert_eq!(
            machine
                .notice(deleting, start)
                .map(|notice| notice.offers_reconnect()),
            Some(false)
        );
    }

    fn status(machine: &mut Machine, status: Value, facts: Facts, now: Instant) -> Vec<Command> {
        machine.handle(
            Event::Environment {
                status: &status,
                interactive: false,
            },
            facts,
            now,
        )
    }

    /// REGRESSION GUARD (2026-12-16): every staging deploy dropped each open
    /// cloud and Zapper chat's connection and the strip said "Reconnecting
    /// to the computer" with a Reconnect button. A restart-length outage
    /// now shows nothing; a long one says calmly that Zuse cloud is out of
    /// reach (not the computer), without a button, and clears on recovery.
    #[test]
    fn a_deploy_restart_is_silent_and_a_long_outage_is_calm() {
        use crate::state::connection_health::SETTLE;
        let start = Instant::now();
        let secs = Duration::from_secs;
        let ready = facts("ready");
        let mut connected = ready;
        connected.link = Link::Connected;
        let mut down = ready;
        down.link = Link::Down;
        let mut machine = owner();
        environment(&mut machine, "ready", ready);
        machine.handle(Event::ConnectFinished { connected: true }, connected, start);

        // A 3 s restart.
        status(
            &mut machine,
            json!({"state":"reconnecting","fault":"cloud"}),
            down,
            start,
        );
        for at in 0..=3 {
            assert_eq!(machine.notice(down, start + secs(at)), None, "{at}s");
        }
        status(
            &mut machine,
            json!({"state":"ready","epoch":2}),
            down,
            start + secs(3),
        );
        machine.handle(Event::Observed, connected, start + secs(3));
        for at in 3..=20 {
            assert_eq!(machine.notice(connected, start + secs(at)), None, "{at}s");
        }

        // A 15 s outage.
        let start = start + secs(60);
        status(
            &mut machine,
            json!({"state":"reconnecting","fault":"cloud"}),
            down,
            start,
        );
        assert_eq!(machine.notice(down, start + secs(9)), None);
        let notice = machine.notice(down, start + secs(15)).unwrap();
        assert_eq!(notice, Notice::Retrying(Fault::Cloud));
        assert!(!notice.offers_reconnect(), "no Reconnect while retrying");
        status(
            &mut machine,
            json!({"state":"ready","epoch":3}),
            down,
            start + secs(15),
        );
        machine.handle(Event::Observed, connected, start + secs(15));
        assert_eq!(machine.notice(connected, start + secs(15) + SETTLE), None);
    }

    /// A ready connection the tools could not use is the controller's to
    /// replace, on its own backoff; its next ready status connects again.
    /// No timer of this chat's own, and nothing blames the computer.
    #[test]
    fn a_failed_connect_asks_the_controller_to_replace_it() {
        let mut machine = owner();
        let now = Instant::now();
        let row = facts("ready");
        assert_eq!(
            environment(&mut machine, "ready", row),
            vec![Command::Connect]
        );
        assert_eq!(
            machine.handle(Event::ConnectFinished { connected: false }, row, now),
            vec![Command::Retry { interactive: false }]
        );
        assert_eq!(machine.value_with(row).failure, None);
        assert_eq!(machine.notice(row, now), None, "a short drop shows nothing");
        assert_eq!(
            status(&mut machine, json!({"state": "reconnecting"}), row, now),
            vec![]
        );
        assert_eq!(
            machine.notice(row, now + crate::state::connection_health::SHOW_AFTER),
            Some(Notice::Retrying(Fault::Cloud)),
            "a lasting one says it is reconnecting"
        );
        assert_eq!(
            status(
                &mut machine,
                json!({"state": "ready", "epoch": 2}),
                row,
                now
            ),
            vec![Command::Connect]
        );
        let mut connected = row;
        connected.link = Link::Connected;
        machine.handle(Event::ConnectFinished { connected: true }, connected, now);
        assert_eq!(
            machine.notice(connected, now + crate::state::connection_health::SHOW_AFTER),
            None
        );
    }

    /// Every way the computer's connection goes down comes back with no
    /// user action: the controller retries and its ready status reconnects
    /// the tools. Reconnect is never needed.
    #[test]
    fn every_failure_class_recovers_without_the_user() {
        let now = Instant::now();
        let later = now + crate::state::connection_health::SHOW_AFTER;
        let ready = facts("ready");
        let mut connected = ready;
        connected.link = Link::Connected;
        let mut down = ready;
        down.link = Link::Down;
        let mut stopped_link = ready;
        stopped_link.link = Link::Stopped;
        let start = || {
            let mut machine = owner();
            environment(&mut machine, "ready", ready);
            machine.handle(Event::ConnectFinished { connected: true }, connected, now);
            machine
        };

        // The live socket dropped; the attached link reconnects itself.
        let mut machine = start();
        assert_eq!(machine.handle(Event::Observed, down, now), vec![]);
        assert_eq!(
            machine.notice(down, later),
            Some(Notice::Retrying(Fault::Computer))
        );
        machine.handle(Event::Observed, connected, now);
        assert_eq!(machine.notice(connected, later), None, "socket drop");

        // The controller's connection dropped and is retrying.
        let mut machine = start();
        status(&mut machine, json!({"state": "reconnecting"}), down, now);
        assert_eq!(
            machine.notice(down, later),
            Some(Notice::Retrying(Fault::Cloud))
        );
        // An older controller's transient blocked state still reconnects
        // when it turns ready.
        status(
            &mut machine,
            json!({"state": "ready", "epoch": 3}),
            down,
            now,
        );
        machine.handle(Event::Observed, connected, now);
        assert_eq!(machine.notice(connected, later), None, "controller retry");

        // The tools could not be opened on a ready connection.
        let mut machine = owner();
        environment(&mut machine, "ready", ready);
        assert_eq!(
            machine.handle(Event::ConnectFinished { connected: false }, ready, now),
            vec![Command::Retry { interactive: false }]
        );
        status(&mut machine, json!({"state": "reconnecting"}), ready, now);
        assert_eq!(
            status(
                &mut machine,
                json!({"state": "ready", "epoch": 4}),
                ready,
                now
            ),
            vec![Command::Connect]
        );
        machine.handle(Event::ConnectFinished { connected: true }, connected, now);
        assert_eq!(machine.notice(connected, later), None, "failed connect");

        // The attached link ended for good (the runtime was replaced).
        let mut machine = start();
        assert_eq!(
            machine.handle(Event::Observed, stopped_link, now),
            vec![Command::Detach, Command::Retry { interactive: false }]
        );
        assert_eq!(
            status(
                &mut machine,
                json!({"state": "ready", "epoch": 5}),
                ready,
                now
            ),
            vec![Command::Connect]
        );
        machine.handle(Event::ConnectFinished { connected: true }, connected, now);
        assert_eq!(machine.notice(connected, later), None, "replaced runtime");

        // The controller itself did not answer the watch.
        let mut machine = start();
        assert_eq!(
            machine.handle(
                Event::EnvironmentUnavailable { interactive: false },
                down,
                now
            ),
            vec![Command::RetryAfter(WATCH_RETRY)]
        );
        assert_eq!(
            machine.handle(Event::RetryDue, down, now),
            vec![Command::Watch { interactive: false }]
        );
        status(
            &mut machine,
            json!({"state": "ready", "epoch": 6}),
            down,
            now,
        );
        machine.handle(Event::Observed, connected, now);
        assert_eq!(machine.notice(connected, later), None, "watch unavailable");
    }

    /// A typed stop shows its reason at once, and clears when the
    /// controller connects again (signing in, switching back).
    #[test]
    fn a_typed_stop_shows_its_reason_until_it_lifts() {
        let mut machine = owner();
        let now = Instant::now();
        let row = facts("ready");
        environment(&mut machine, "ready", row);
        machine.handle(Event::ConnectFinished { connected: true }, row, now);
        status(
            &mut machine,
            json!({"state": "blocked", "reason": "signedOut",
                   "message": "Sign in to connect to cloud workspaces."}),
            row,
            now,
        );
        assert_eq!(
            machine.notice(row, now),
            Some(Notice::GaveUp(
                "Sign in to connect to cloud workspaces.".into()
            ))
        );
        assert_eq!(
            status(
                &mut machine,
                json!({"state": "ready", "epoch": 2}),
                row,
                now
            ),
            vec![Command::Connect]
        );
        assert_eq!(machine.notice(row, now), None);
        // A sleep is the computer's own state, never the strip.
        status(
            &mut machine,
            json!({"state": "paused", "reason": "asleep", "message": "asleep"}),
            facts("paused"),
            now,
        );
        assert_eq!(
            machine.notice(
                facts("paused"),
                now + crate::state::connection_health::SHOW_AFTER
            ),
            None
        );
    }

    /// The strip's Reconnect is the controller's retry, not a new watch.
    #[test]
    fn reconnect_is_the_controllers_retry() {
        let mut machine = owner();
        let now = Instant::now();
        let mut row = facts("ready");
        environment(&mut machine, "ready", row);
        machine.handle(Event::ConnectFinished { connected: true }, row, now);
        row.link = Link::Down;
        assert_eq!(
            machine.handle(Event::Reconnect, row, now),
            vec![Command::Retry { interactive: false }]
        );
    }

    /// The tools' connection ended for good: a new one opens.
    #[test]
    fn a_stopped_connection_is_replaced() {
        let mut machine = owner();
        let mut row = facts("ready");
        environment(&mut machine, "ready", row);
        machine.handle(
            Event::ConnectFinished { connected: true },
            row,
            Instant::now(),
        );
        row.link = Link::Stopped;
        assert_eq!(
            machine.handle(Event::Observed, row, Instant::now()),
            vec![Command::Detach, Command::Retry { interactive: false }]
        );
        row.link = Link::Down;
        assert_eq!(
            machine.handle(Event::HistoryApplied, row, Instant::now()),
            vec![Command::RetryLink]
        );
        assert_eq!(
            machine.handle(Event::LinkStopped, row, Instant::now()),
            vec![Command::Detach, Command::Connect]
        );
    }

    #[test]
    fn a_row_going_to_sleep_detaches_the_tools() {
        let mut machine = owner();
        let mut row = facts("paused");
        row.link = Link::Connected;
        assert_eq!(
            machine.handle(Event::Row, row, Instant::now()),
            vec![Command::Detach]
        );
        row.link = Link::None;
        assert_eq!(machine.handle(Event::Row, row, Instant::now()), vec![]);
    }

    /// #626: Wake resumed the computer, but the row stayed "paused" and
    /// nothing read it again, so the chat kept showing Sleeping.
    #[test]
    fn a_wake_shows_until_the_row_wakes_and_reads_it_again() {
        let asleep = facts("paused");
        let mut machine = owner();
        environment(&mut machine, "paused", asleep);
        assert_eq!(
            machine.handle(Event::ToggleSleep, asleep, Instant::now()),
            vec![Command::Watch { interactive: true }]
        );
        assert!(machine.value_with(asleep).waking);
        assert_eq!(
            environment(&mut machine, "starting", asleep),
            vec![Command::ReadRow]
        );
        assert_eq!(environment(&mut machine, "starting", asleep), vec![]);
        assert_eq!(
            environment(&mut machine, "ready", asleep),
            vec![Command::ReadRow]
        );
        assert!(machine.value_with(asleep).waking, "its row still says so");
        machine.handle(Event::Row, facts("ready"), Instant::now());
        assert!(!machine.value_with(facts("ready")).waking);
        assert!(!machine.value_with(asleep).waking, "a later sleep is new");
        for settled in ["paused", "blocked", "failed", "error"] {
            machine.handle(Event::ToggleSleep, asleep, Instant::now());
            assert!(machine.value_with(asleep).waking);
            environment(&mut machine, settled, asleep);
            assert!(!machine.value_with(asleep).waking, "{settled}");
        }
    }
}

//! Whether this conversation's cloud computer is up, waking, asleep or
//! reconnecting, and what to do next. Events go in: the account check, the
//! computer's connection status, its tools' connection, sleep results,
//! timers and wake requests. One availability value and the commands to
//! issue come out; the conversation runs them against the cloud RPC streams
//! (`CLOUD_ENVIRONMENT`, `CLOUD_PAUSE`) and a clock.
//!
//! Facts the machine does not own (the computer's row, the computer menu's
//! operations, the attached tools) are read afresh with every event.
use super::reconnect::{self, Backoff};
use crate::state::{Access, CloudAvailability, Controls, Lifecycle, Tools};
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
    RetryDue,
    NoticeDue,
    /// The strip's Reconnect.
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
    /// Drop the attached tools.
    Detach,
    /// `RetryDue` after the delay (sooner when this machine wakes).
    RetryAfter(Duration),
    /// `NoticeDue` after the delay.
    NoticeAfter(Duration),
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
    Paused,
}

#[derive(Default)]
pub(super) struct Machine {
    access: Access,
    environment: Environment,
    watching: bool,
    connecting: bool,
    backoff: Backoff,
    retry_pending: bool,
    notice_pending: bool,
    /// The attempt in flight was asked for with Reconnect.
    manual: bool,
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
                self.backoff = Backoff::default();
                self.retry_pending = false;
                self.notice_pending = false;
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
                if self.facts.row.up()
                    && (!self.watching || self.environment == Environment::Paused)
                    && !self.retry_pending
                {
                    self.retry();
                }
            }
            Event::Observed => {
                // The tools' connection ended for good (the runtime updated
                // in place, so its identity changed): open a new one rather
                // than leave the tools disconnected.
                if self.owner() && !self.connecting && self.facts.link == Link::Stopped {
                    self.detach();
                    self.retry();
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
                self.reconnect_later(false, now);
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
                let manual = std::mem::take(&mut self.manual);
                if self.owner() {
                    if connected {
                        self.backoff.succeeded();
                        self.retry_pending = false;
                        self.notice_pending = false;
                    } else {
                        self.reconnect_later(manual, now);
                    }
                }
            }
            Event::LinkStopped => {
                self.detach();
                self.connect();
            }
            Event::RetryDue => {
                self.retry_pending = false;
                self.retry();
            }
            Event::NoticeDue => {
                self.notice_pending = false;
                if self.backoff.failing() && !self.backoff.visible() {
                    self.backoff.show();
                    self.fail("Couldn't connect to the computer.");
                }
            }
            Event::Reconnect => {
                self.retry_pending = false;
                self.manual = true;
                self.retry();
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
                    self.backoff = Backoff::default();
                    self.retry_pending = false;
                    self.notice_pending = false;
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
                self.watching = false;
                self.connecting = false;
            }
            Event::RuntimeReplaced => self.connecting = false,
        }
        std::mem::take(&mut self.commands)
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
    pub(super) fn notice_pending(&self) -> bool {
        self.notice_pending
    }
    /// The tools' failure has lasted (or a Reconnect failed): the strip shows.
    pub(super) fn notice_shown(&self) -> bool {
        self.backoff.visible()
    }
    #[cfg(test)]
    pub(super) fn failing(&self) -> bool {
        self.backoff.failing()
    }
    #[cfg(test)]
    pub(super) fn authorize_for_test(&mut self) {
        self.access = Access::Owner;
    }
    #[cfg(test)]
    pub(super) fn environment_ready_for_test(&mut self) {
        self.environment = Environment::Ready;
    }

    fn environment(&mut self, status: &Value, interactive: bool) {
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
        let before = std::mem::replace(
            &mut self.environment,
            match state {
                Some("ready") => Environment::Ready,
                Some("starting") => Environment::Starting,
                Some("paused") => Environment::Paused,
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
        if !self.owner() || interactive && (self.facts.operation || !self.facts.controls) {
            return;
        }
        self.watching = true;
        self.commands.push(Command::Watch { interactive });
    }

    /// A pending backoff wait is honored; its timer, Reconnect, a file tab
    /// asking for the computer, or the connection coming back clear it.
    fn connect(&mut self) {
        if !self.owner() || self.connecting || self.retry_pending {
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

    /// Try the tools again. The environment is watched afresh, which asks a
    /// connection that gave up to try again; its ready status then opens the
    /// tools. Never resumes a sleeping computer.
    fn retry(&mut self) {
        if !self.owner()
            || self.connecting
            || self.facts.row.sleeping()
            || self.facts.link == Link::Connected
        {
            return;
        }
        if !self.facts.operation {
            self.watch(false);
        }
    }

    /// The tools did not connect: try again after a backoff. Only a failure
    /// that lasts is shown.
    fn reconnect_later(&mut self, manual: bool, now: Instant) {
        let first = !self.backoff.failing();
        let shown = self.backoff.visible();
        let delay = self.backoff.failed(now, manual);
        if self.backoff.visible() && !shown {
            self.fail("Couldn't connect to the computer.");
        }
        if first && !self.backoff.visible() {
            // Shown once the failure has lasted, even while an attempt or a
            // wait is still running.
            self.notice_pending = true;
            self.commands
                .push(Command::NoticeAfter(reconnect::SHOW_AFTER));
        }
        self.retry_pending = true;
        self.commands.push(Command::RetryAfter(delay));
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

    #[test]
    fn a_wake_the_computer_refuses_says_why() {
        let mut machine = owner();
        let mut locked = facts("paused");
        locked.controls = false;
        assert_eq!(
            machine.handle(Event::Wake(Wake::File), locked, Instant::now()),
            vec![]
        );
        assert_eq!(
            machine.value_with(locked).failure.as_deref(),
            Some("The computer can't be woken right now.")
        );
        // The next request clears the old reason.
        let asleep = facts("paused");
        machine.handle(Event::Wake(Wake::File), asleep, Instant::now());
        assert_eq!(machine.value_with(asleep).failure, None);

        for (status, failure) in [
            (json!({"state":"failed"}), "The computer couldn't start."),
            (
                json!({"state":"blocked","message":"Out of capacity."}),
                "Out of capacity.",
            ),
            (json!({"state":"blocked"}), "Couldn't reach the computer."),
        ] {
            machine.handle(
                Event::Environment {
                    status: &status,
                    interactive: true,
                },
                asleep,
                Instant::now(),
            );
            assert_eq!(machine.value_with(asleep).failure.as_deref(), Some(failure));
        }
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

    /// The connection status saying paused puts the computer to sleep for
    /// every surface, even before its row catches up.
    #[test]
    fn a_paused_connection_reads_as_asleep() {
        let mut machine = owner();
        let row = facts("ready");
        environment(&mut machine, "paused", row);
        let value = machine.value_with(row);
        assert!(value.sleeping() && !value.online() && !value.ready());
        // Retired transport (blocked) never does.
        environment(&mut machine, "blocked", row);
        assert!(machine.value_with(row).online());
    }

    /// 7b667194: a brief failure retries quietly; Reconnect tries at once.
    #[test]
    fn failed_tools_retry_after_a_backoff_and_reconnect_skips_it() {
        let mut machine = owner();
        let now = Instant::now();
        let row = facts("ready");
        assert_eq!(
            environment(&mut machine, "ready", row),
            vec![Command::Connect]
        );
        assert_eq!(
            machine.handle(Event::ConnectFinished { connected: false }, row, now),
            vec![
                Command::NoticeAfter(reconnect::SHOW_AFTER),
                Command::RetryAfter(Duration::from_secs(1))
            ]
        );
        assert_eq!(machine.value_with(row).failure, None, "silent at first");
        // Waiting out the backoff: a new ready status does not connect.
        assert_eq!(environment(&mut machine, "ready", row), vec![]);
        assert_eq!(
            machine.handle(Event::Reconnect, row, now),
            vec![Command::Watch { interactive: false }]
        );
        assert_eq!(
            environment(&mut machine, "ready", row),
            vec![Command::Connect]
        );
        machine.handle(Event::ConnectFinished { connected: false }, row, now);
        assert!(machine.notice_shown(), "a failed Reconnect shows at once");
        assert_eq!(
            machine.value_with(row).failure.as_deref(),
            Some("Couldn't connect to the computer.")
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
            vec![Command::Detach, Command::Watch { interactive: false }]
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

    /// #607: a message woke the computer on the server. The watch that read
    /// it asleep waits for an explicit retry, so the tools never opened.
    #[test]
    fn a_row_that_woke_asks_a_watch_that_read_it_asleep_to_look_again() {
        let mut machine = owner();
        environment(&mut machine, "paused", facts("paused"));
        assert_eq!(
            machine.handle(Event::Row, facts("provisioning"), Instant::now()),
            vec![],
            "still starting"
        );
        assert_eq!(
            machine.handle(Event::Row, facts("ready"), Instant::now()),
            vec![Command::Watch { interactive: false }]
        );
        environment(&mut machine, "starting", facts("ready"));
        assert_eq!(
            machine.handle(Event::Row, facts("ready"), Instant::now()),
            vec![],
            "a watch that is getting there is left alone"
        );
    }

    /// #607: the status turns ready after the row was read mid-wake; the
    /// chat kept showing "Resuming computer".
    #[test]
    fn a_ready_status_reads_a_row_from_before_the_wake_again() {
        let mut machine = owner();
        assert_eq!(
            environment(&mut machine, "ready", facts("provisioning")),
            vec![Command::ReadRow, Command::Connect]
        );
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

    /// #626: a Wake pressed while the sleep is still running was dropped.
    #[test]
    fn a_wake_during_a_sleep_runs_once_it_ends() {
        let mut machine = owner();
        assert_eq!(
            machine.handle(Event::Sleep, facts("ready"), Instant::now()),
            vec![Command::Detach, Command::Pause]
        );
        let mut row = facts("pausing");
        row.operation = true;
        assert_eq!(
            machine.handle(Event::ToggleSleep, row, Instant::now()),
            vec![]
        );
        assert!(machine.value_with(row).waking);
        assert_eq!(
            machine.handle(
                Event::SleepFinished { ok: true },
                facts("paused"),
                Instant::now()
            ),
            vec![Command::Watch { interactive: true }]
        );
    }
}

//! Whether a cloud computer's connection is healthy, and whether the user
//! should hear about it. Every surface that talks about the connection (the
//! cloud chat's strip, an Intern chat's strip, the header's cloud icon and the
//! computer menu) reads this one value; none of them keeps a check or a timer
//! of its own.
//!
//! Short outages are silent. A deploy restarts Zuse cloud in seconds and the
//! controller reconnects on its own, so a drop says nothing until it has
//! lasted `SHOW_AFTER`. Once shown, the notice clears only after the
//! connection has stayed up for `SETTLE`, and an outage that comes back
//! within `SETTLE` is the same outage, so a connection that drops repeatedly
//! cannot make the notice flash on and off. Reconnect is offered only when
//! the controller has stopped retrying on its own, and never for a
//! conversation that ended (its Intern or computer deleted, its chat
//! archived): that one says so quietly and for good.
use super::Ended;
use gpui::SharedString;
use std::time::{Duration, Instant};

/// A drop shorter than this shows nothing: a restart or a network blip
/// comes back on its own well within it.
pub(crate) const SHOW_AFTER: Duration = Duration::from_secs(10);
/// How long the connection must stay up before an outage is over: it hides
/// the notice and a later drop starts a new outage.
pub(crate) const SETTLE: Duration = Duration::from_secs(2);

/// Which side is down while the connection retries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Fault {
    /// This app cannot reach Zuse cloud. The computer keeps working.
    #[default]
    Cloud,
    /// Zuse cloud answers, but the computer itself is offline, starting or
    /// restarting.
    Computer,
}
impl Fault {
    /// The controller's status names the side (`fault`). Without one, a
    /// starting computer is the computer and anything else is the connection.
    pub(crate) fn of_status(status: &serde_json::Value) -> Self {
        match status["fault"].as_str() {
            Some("computer") => Self::Computer,
            Some("cloud") => Self::Cloud,
            _ if status["state"] == "starting" => Self::Computer,
            _ => Self::Cloud,
        }
    }
}

/// What the connection is doing now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Observation {
    /// Connected, or nothing to report (asleep, not this account's).
    Healthy,
    /// Down, and the controller is retrying on its own.
    Retrying(Fault),
    /// The controller stopped retrying, for this reason.
    GaveUp(SharedString),
    /// The conversation ended: nothing reconnects it.
    Ended(Ended),
}

/// What the user is told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Notice {
    /// Down for a while; retrying on its own. Calm, with no button.
    Retrying(Fault),
    /// Automatic retry stopped: the reason, and a way to try again.
    GaveUp(SharedString),
    /// The conversation ended (deleted or archived). One quiet line and no
    /// button: Reconnect cannot bring it back.
    Ended(Ended),
}
impl Notice {
    /// Only a connection that stopped retrying offers Reconnect; an ended
    /// conversation never does.
    pub(crate) fn offers_reconnect(&self) -> bool {
        matches!(self, Self::GaveUp(_))
    }
    /// The same notice for an Intern's conversation: its Intern went.
    pub(crate) fn for_intern(self, intern: bool) -> Self {
        match self {
            Self::Ended(ended) => Self::Ended(ended.for_intern(intern)),
            other => other,
        }
    }
    /// The strip's text.
    pub(crate) fn text(&self) -> SharedString {
        match self {
            Self::Retrying(Fault::Cloud) => CLOUD_UNREACHABLE.into(),
            Self::Retrying(Fault::Computer) => COMPUTER_RECONNECTING.into(),
            Self::GaveUp(reason) => reason.clone(),
            Self::Ended(ended) => ended.text().into(),
        }
    }
}
/// This app lost Zuse cloud; the computer is fine.
pub(crate) const CLOUD_UNREACHABLE: &str =
    "Can't reach Zuse cloud. Retrying… The chat is saved and work keeps running on the computer.";
/// Zuse cloud is fine; the computer is not connected to it.
pub(crate) const COMPUTER_RECONNECTING: &str =
    "The computer is reconnecting… The chat is saved and picks up when it's back.";

#[derive(Clone, Debug, Default)]
pub(crate) struct ConnectionHealth {
    /// When the current outage began.
    down_since: Option<Instant>,
    /// Up again since, during an outage that has not settled yet.
    up_since: Option<Instant>,
    fault: Fault,
    gave_up: Option<SharedString>,
    /// Terminal: once ended, nothing else is observed.
    ended: Option<Ended>,
}

impl ConnectionHealth {
    /// Record what the connection is doing at `now`. Repeating the same
    /// observation changes nothing.
    pub(crate) fn observe(&mut self, observation: Observation, now: Instant) {
        if self.ended.is_some() {
            return;
        }
        if self.settled(now) {
            self.down_since = None;
            self.up_since = None;
        }
        match observation {
            Observation::Healthy => {
                self.gave_up = None;
                if self.down_since.is_some() && self.up_since.is_none() {
                    self.up_since = Some(now);
                }
            }
            Observation::Retrying(fault) => {
                self.gave_up = None;
                self.fault = fault;
                self.up_since = None;
                self.down_since.get_or_insert(now);
            }
            Observation::GaveUp(reason) => {
                self.gave_up = Some(reason);
                self.up_since = None;
                self.down_since.get_or_insert(now);
            }
            Observation::Ended(ended) => {
                self.ended = Some(ended);
                self.gave_up = None;
                self.down_since = None;
                self.up_since = None;
            }
        }
    }
    /// What to tell the user at `now`, if anything.
    pub(crate) fn notice(&self, now: Instant) -> Option<Notice> {
        if let Some(ended) = self.ended {
            return Some(Notice::Ended(ended));
        }
        if let Some(reason) = &self.gave_up {
            return Some(Notice::GaveUp(reason.clone()));
        }
        let since = self.down_since?;
        (!self.settled(now) && now.saturating_duration_since(since) >= SHOW_AFTER)
            .then_some(Notice::Retrying(self.fault))
    }
    /// When `notice` next changes with no new observation: a pending
    /// outage reaching `SHOW_AFTER`, or a recovery reaching `SETTLE`. The
    /// owner repaints then.
    pub(crate) fn next_change(&self, now: Instant) -> Option<Instant> {
        if self.gave_up.is_some() || self.ended.is_some() {
            return None;
        }
        let since = self.down_since?;
        if let Some(up) = self.up_since {
            return Some(up + SETTLE).filter(|at| *at > now);
        }
        Some(since + SHOW_AFTER).filter(|at| *at > now)
    }
    fn settled(&self, now: Instant) -> bool {
        self.up_since
            .is_some_and(|up| now.saturating_duration_since(up) >= SETTLE)
    }
}

/// A failed read that never reached Zuse cloud (the network, the local
/// engine, or a proxy answering for the service): it says nothing about the
/// computer, and the connection's health speaks for it.
pub(crate) fn unreachable_error(reason: &str) -> bool {
    reason == "connection closed"
        || reason.starts_with("transport: ")
        || reason.ends_with(zuse_protocol::cloud_task_commands::TASK_UNREACHABLE)
        || reason.starts_with("Cloud service is unavailable")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }
    /// The connection went down at `start` and came back after `outage`.
    fn outage(health: &mut ConnectionHealth, start: Instant, outage: Duration) {
        health.observe(Observation::Retrying(Fault::Cloud), start);
        health.observe(Observation::Healthy, start + outage);
    }

    #[test]
    fn a_three_second_outage_shows_nothing() {
        let start = Instant::now();
        let mut health = ConnectionHealth::default();
        health.observe(Observation::Retrying(Fault::Cloud), start);
        for at in 0..=3 {
            assert_eq!(health.notice(start + secs(at)), None, "{at}s");
        }
        health.observe(Observation::Healthy, start + secs(3));
        for at in 3..=30 {
            assert_eq!(health.notice(start + secs(at)), None, "{at}s");
        }
    }

    #[test]
    fn a_fifteen_second_outage_shows_the_status() {
        let start = Instant::now();
        let mut health = ConnectionHealth::default();
        health.observe(Observation::Retrying(Fault::Cloud), start);
        assert_eq!(health.notice(start + secs(9)), None);
        assert_eq!(
            health.next_change(start + secs(9)),
            Some(start + SHOW_AFTER)
        );
        assert_eq!(
            health.notice(start + secs(10)),
            Some(Notice::Retrying(Fault::Cloud))
        );
        assert_eq!(
            health.notice(start + secs(15)),
            Some(Notice::Retrying(Fault::Cloud))
        );
    }

    #[test]
    fn recovery_clears_it() {
        let start = Instant::now();
        let mut health = ConnectionHealth::default();
        outage(&mut health, start, secs(15));
        let back = start + secs(15);
        // Held briefly so a connection that drops again at once does not
        // flash the notice off and on.
        assert!(health.notice(back).is_some());
        assert_eq!(health.next_change(back), Some(back + SETTLE));
        assert_eq!(health.notice(back + SETTLE), None);
        assert_eq!(health.next_change(back + SETTLE), None);
        // A new short drop afterwards is a new outage: silent again.
        health.observe(Observation::Retrying(Fault::Cloud), back + secs(20));
        assert_eq!(health.notice(back + secs(23)), None);
    }

    #[test]
    fn no_reconnect_button_while_retries_continue() {
        let start = Instant::now();
        let mut health = ConnectionHealth::default();
        health.observe(Observation::Retrying(Fault::Computer), start);
        for at in [10, 60, 600, 3600] {
            let notice = health.notice(start + secs(at)).unwrap();
            assert!(!notice.offers_reconnect(), "{at}s");
            assert_eq!(notice.text(), COMPUTER_RECONNECTING);
        }
        // Only once the controller stops retrying is Reconnect offered, and
        // at once: waiting longer cannot help.
        health.observe(
            Observation::GaveUp("Sign in again.".into()),
            start + secs(3601),
        );
        let notice = health.notice(start + secs(3601)).unwrap();
        assert!(notice.offers_reconnect());
        assert_eq!(notice.text(), "Sign in again.");
        health.observe(Observation::Healthy, start + secs(3700));
        assert!(health.notice(start + secs(3700) + SETTLE).is_none());
    }

    /// REGRESSION GUARD (2026-12-17): a deleted Intern's chat said
    /// "Unarchive this thread before connecting." with Reconnect. An ended
    /// conversation says so quietly, at once and for good: no Reconnect,
    /// no timer, and no later observation brings a retry back.
    #[test]
    fn an_ended_conversation_never_offers_reconnect() {
        let start = Instant::now();
        let mut health = ConnectionHealth::default();
        health.observe(Observation::Retrying(Fault::Computer), start);
        health.observe(Observation::Ended(Ended::Deleted), start + secs(1));
        let notice = health.notice(start + secs(1)).unwrap();
        assert!(!notice.offers_reconnect());
        assert_eq!(notice.text(), "This computer was deleted.");
        assert_eq!(
            notice.clone().for_intern(true).text(),
            "This Intern was deleted."
        );
        assert_eq!(health.next_change(start + secs(1)), None);
        for later in [
            Observation::GaveUp("Unarchive this thread before connecting.".into()),
            Observation::Retrying(Fault::Cloud),
            Observation::Healthy,
        ] {
            health.observe(later, start + secs(5));
            assert_eq!(health.notice(start + secs(60)), Some(notice.clone()));
        }
        let mut archived = ConnectionHealth::default();
        archived.observe(Observation::Ended(Ended::Archived), start);
        let notice = archived.notice(start).unwrap();
        assert!(!notice.offers_reconnect());
        assert!(!notice.text().contains("Unarchive"));
    }

    #[test]
    fn it_names_the_side_that_is_down() {
        let start = Instant::now();
        let mut health = ConnectionHealth::default();
        health.observe(Observation::Retrying(Fault::Cloud), start);
        assert_eq!(
            health.notice(start + secs(12)).unwrap().text(),
            CLOUD_UNREACHABLE
        );
        health.observe(Observation::Retrying(Fault::Computer), start + secs(13));
        assert_eq!(
            health.notice(start + secs(13)).unwrap().text(),
            COMPUTER_RECONNECTING
        );
        assert_eq!(
            Fault::of_status(&serde_json::json!({"state":"reconnecting","fault":"computer"})),
            Fault::Computer
        );
        assert_eq!(
            Fault::of_status(&serde_json::json!({"state":"reconnecting"})),
            Fault::Cloud
        );
        assert_eq!(
            Fault::of_status(&serde_json::json!({"state":"starting"})),
            Fault::Computer
        );
    }

    /// A connection that keeps dropping for a moment cannot flash the
    /// notice: short gaps of health are the same outage, and once shown the
    /// notice stays until the connection has settled.
    #[test]
    fn a_flapping_connection_does_not_flash_the_notice() {
        let start = Instant::now();
        let mut health = ConnectionHealth::default();
        let mut shown = Vec::new();
        for second in 0..40u64 {
            let at = start + secs(second);
            // Up for one second in every four.
            let observation = if second % 4 == 3 {
                Observation::Healthy
            } else {
                Observation::Retrying(Fault::Cloud)
            };
            health.observe(observation, at);
            shown.push(health.notice(at).is_some());
        }
        let changes = shown.windows(2).filter(|pair| pair[0] != pair[1]).count();
        assert_eq!(changes, 1, "shown once and held: {shown:?}");
        assert!(!shown[9] && shown[10]);
    }

    #[test]
    fn reads_that_never_reached_cloud_are_not_errors_about_the_computer() {
        assert!(unreachable_error(
            "Cloud service is unavailable. Try again."
        ));
        assert!(unreachable_error("Cloud service is unavailable."));
        assert!(unreachable_error("connection closed"));
        assert!(unreachable_error("transport: broken pipe"));
        assert!(!unreachable_error(
            "The workspace is busy. Wait for its current operation to finish."
        ));
    }
}

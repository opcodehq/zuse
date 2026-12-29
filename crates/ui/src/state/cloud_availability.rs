//! Whether a cloud computer is up, read one way for every surface: the
//! conversation's header and tabs, the sidebar's rows and cards, file tabs
//! waiting on the computer, and the panels that need its tools.
use gpui::{App, SharedString};
use serde_json::Value;
use zuse_protocol::cloud_computers::RefusedStart;

/// A cloud computer's lifecycle as its workspace row reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Lifecycle {
    /// The row names no state yet.
    #[default]
    Unknown,
    Starting,
    Running,
    /// Ready, but its runtime is reported offline.
    Offline,
    /// Going to sleep, or asked to.
    Pausing,
    Asleep,
    Archived,
    Failed,
    Deleted,
}
impl Lifecycle {
    pub(crate) fn of_row(row: &Value) -> Self {
        match row["state"].as_str() {
            Some("deleting" | "deleted") => return Self::Deleted,
            Some("archiving" | "archived") => return Self::Archived,
            Some("paused") => return Self::Asleep,
            Some("pausing") => return Self::Pausing,
            _ => {}
        }
        match row["desiredState"].as_str() {
            Some("archived") => return Self::Archived,
            Some("paused") => return Self::Pausing,
            _ => {}
        }
        match row["state"].as_str() {
            Some("ready") if row["runtimeState"].as_str() == Some("offline") => Self::Offline,
            Some("ready") => Self::Running,
            Some("failed" | "error" | "blocked") => Self::Failed,
            _ if RefusedStart::of(row).is_some() => Self::Failed,
            Some(_) => Self::Starting,
            None => Self::Unknown,
        }
    }
    /// Up and usable: running with its runtime online.
    pub(crate) fn online(self) -> bool {
        self == Self::Running
    }
    /// The server has it running, whatever its runtime reports.
    pub(crate) fn up(self) -> bool {
        matches!(self, Self::Running | Self::Offline)
    }
    /// Asleep, archived or on the way there: a wake has to bring it back.
    pub(crate) fn sleeping(self) -> bool {
        matches!(self, Self::Pausing | Self::Asleep | Self::Archived)
    }
}

/// The start this row's computer was refused, while it has no computer:
/// nothing runs there and nothing will until someone asks again, whatever
/// else the row or a conversation's last message suggests.
pub(crate) fn refused_start(row: &Value) -> Option<RefusedStart<'_>> {
    (Lifecycle::of_row(row) == Lifecycle::Failed)
        .then(|| RefusedStart::of(row))
        .flatten()
}

impl super::AppState {
    /// Why the cloud computer this state reads never started, from the
    /// account's list (this computer's state holds it).
    pub(crate) fn start_refused(&self, cx: &App) -> Option<&'static str> {
        let workspace = self.cloud_target(cx)?.workspace;
        let this = crate::computers::this_computer_state(cx)?;
        let row = this.read(cx).cloud_sidebar_workspace(&workspace, cx)?;
        refused_start(row).map(RefusedStart::title)
    }
}

/// Whether a cloud computer came up without this side asking (the server
/// woke it for a message, a Discord request or a worker's report), given
/// its row and whether this side's connection to it had stopped (it read
/// asleep, or nothing watches it). Then the connection is opened again,
/// non-interactively, so its live data resumes with no visible reconnect.
/// One answer for a cloud chat and for a cloud computer opened as another
/// computer (a cloud Intern's). A computer still asleep or still starting
/// never is: nothing that asks this wakes one.
pub(crate) fn woke_on_its_own(row: Lifecycle, stopped: bool) -> bool {
    stopped && row.up()
}

/// Whether the signed-in account may use the computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Access {
    #[default]
    Checking,
    Owner,
    /// Another account's now, or no longer available.
    Revoked,
}

/// The computer's tools (files, terminal, the live transcript).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tools {
    /// The computer's connection is not ready to open them.
    #[default]
    Unreachable,
    /// They can be opened and are not.
    Detached,
    /// Opening, or attached and reconnecting.
    Connecting,
    Connected,
}

/// Whether the computer takes a wake, a sleep or a new connection now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Controls {
    #[default]
    Free,
    /// A sleep or a computer action is in flight.
    Busy,
    /// A computer action awaits a retry, or a repair or recreation runs.
    Locked,
}

/// A cloud computer's availability, as its conversation publishes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CloudAvailability {
    pub(crate) access: Access,
    /// The row's lifecycle; a computer whose connection reports it paused
    /// reads as asleep.
    pub(crate) lifecycle: Lifecycle,
    /// Asleep, and the user asked it to wake.
    pub(crate) waking: bool,
    pub(crate) tools: Tools,
    pub(crate) controls: Controls,
    /// Why the last wake or connection did not bring the computer up. A new
    /// request clears it.
    pub(crate) failure: Option<SharedString>,
}
impl CloudAvailability {
    /// The header glyph is green, the sidebar row's cloud is lit.
    pub(crate) fn online(&self) -> bool {
        self.access != Access::Revoked && self.lifecycle.online()
    }
    /// Running in the menu's sense: an offline runtime still counts, since
    /// its machine is up.
    pub(crate) fn running(&self) -> bool {
        matches!(self.lifecycle, Lifecycle::Running | Lifecycle::Offline)
    }
    pub(crate) fn sleeping(&self) -> bool {
        self.lifecycle.sleeping()
    }
    /// Its tools are connected and usable: panels open at once.
    pub(crate) fn ready(&self) -> bool {
        self.access == Access::Owner
            && !self.sleeping()
            && self.tools == Tools::Connected
            && self.controls != Controls::Locked
    }
    /// A wake can start now.
    pub(crate) fn can_wake(&self) -> bool {
        self.controls == Controls::Free
    }

    /// Single canonical notice for the whole screen, derived from three
    /// orthogonal dimensions: Access (terminal revocation), Computer Lifecycle
    /// (sleeping / waking / ended), and Link Health (hysteresis + gave up).
    pub(crate) fn notice(
        &self,
        link: Option<&crate::state::connection_health::Notice>,
    ) -> Option<AvailabilityNotice> {
        use crate::state::connection_health::Notice;
        if self.access == Access::Revoked {
            return Some(AvailabilityNotice::Revoked);
        }
        if let Some(Notice::Ended(ended)) = link {
            return Some(AvailabilityNotice::Ended(*ended));
        }
        if self.waking {
            return Some(AvailabilityNotice::Waking);
        }
        if self.sleeping() {
            return Some(AvailabilityNotice::Sleeping);
        }
        match link {
            Some(Notice::GaveUp(reason)) => {
                Some(AvailabilityNotice::ReconnectNeeded(reason.clone()))
            }
            Some(Notice::Retrying(fault)) => Some(AvailabilityNotice::CatchingUp(*fault)),
            _ => None,
        }
    }
}

/// One derived user-facing availability state for a cloud conversation.
/// Terminal states (`Revoked`, `Ended`) always outrank transient `CatchingUp`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AvailabilityNotice {
    Revoked,
    Ended(crate::state::conversation_end::Ended),
    Waking,
    Sleeping,
    CatchingUp(crate::state::connection_health::Fault),
    ReconnectNeeded(SharedString),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The sidebar, the header and the menus read a row the same way: a
    /// row green in one and grey in another was the bug each definition of
    /// "online" kept reintroducing.
    #[test]
    fn a_row_is_online_only_while_ready_and_its_runtime_is_up() {
        for (row, lifecycle) in [
            (json!({"state":"ready"}), Lifecycle::Running),
            (
                json!({"state":"ready","runtimeState":"online"}),
                Lifecycle::Running,
            ),
            (
                json!({"state":"ready","runtimeState":"offline"}),
                Lifecycle::Offline,
            ),
            // Asked to sleep: no longer up, whatever the state says yet.
            (
                json!({"state":"ready","desiredState":"paused"}),
                Lifecycle::Pausing,
            ),
            (json!({"state":"pausing"}), Lifecycle::Pausing),
            (json!({"state":"paused"}), Lifecycle::Asleep),
            (json!({"state":"archived"}), Lifecycle::Archived),
            (
                json!({"state":"ready","desiredState":"archived"}),
                Lifecycle::Archived,
            ),
            (json!({"state":"provisioning"}), Lifecycle::Starting),
            (json!({"state":"blocked"}), Lifecycle::Failed),
            (
                json!({"state":"deleted","desiredState":"archived"}),
                Lifecycle::Deleted,
            ),
            (json!({}), Lifecycle::Unknown),
        ] {
            let read = Lifecycle::of_row(&row);
            assert_eq!(read, lifecycle, "{row}");
            assert_eq!(read.online(), lifecycle == Lifecycle::Running, "{row}");
        }
    }

    /// A computer the server woke while this side read it asleep is
    /// connected again; one still asleep, starting or going to sleep is
    /// left alone (never woken from here), and so is one already watched.
    #[test]
    fn only_a_stopped_connection_to_a_computer_that_is_up_reconnects() {
        for (state, woke) in [
            ("ready", true),
            ("provisioning", false),
            ("pausing", false),
            ("paused", false),
            ("archived", false),
            ("deleted", false),
        ] {
            let row = Lifecycle::of_row(&json!({ "state": state }));
            assert_eq!(woke_on_its_own(row, true), woke, "{state}");
            assert!(!woke_on_its_own(row, false), "{state} while watched");
        }
        let offline = Lifecycle::of_row(&json!({"state":"ready","runtimeState":"offline"}));
        assert!(woke_on_its_own(offline, true), "its machine is up");
    }

    #[test]
    fn another_accounts_computer_is_never_online_or_ready() {
        let mut value = CloudAvailability {
            access: Access::Owner,
            lifecycle: Lifecycle::Running,
            tools: Tools::Connected,
            ..CloudAvailability::default()
        };
        assert!(value.online() && value.ready());
        value.access = Access::Revoked;
        assert!(!value.online() && !value.ready());
    }

    #[test]
    fn notice_ranks_terminal_revocation_and_ended_above_catching_up() {
        use crate::state::{
            connection_health::{Fault, Notice},
            conversation_end::Ended,
        };
        let mut avail = CloudAvailability {
            access: Access::Owner,
            lifecycle: Lifecycle::Running,
            tools: Tools::Connected,
            ..CloudAvailability::default()
        };
        assert_eq!(avail.notice(None), None);
        assert_eq!(
            avail.notice(Some(&Notice::Retrying(Fault::Cloud))),
            Some(AvailabilityNotice::CatchingUp(Fault::Cloud))
        );
        assert_eq!(
            avail.notice(Some(&Notice::GaveUp("retry".into()))),
            Some(AvailabilityNotice::ReconnectNeeded("retry".into()))
        );
        assert_eq!(
            avail.notice(Some(&Notice::Ended(Ended::Deleted))),
            Some(AvailabilityNotice::Ended(Ended::Deleted))
        );
        avail.lifecycle = Lifecycle::Asleep;
        assert_eq!(
            avail.notice(Some(&Notice::Retrying(Fault::Computer))),
            Some(AvailabilityNotice::Sleeping)
        );
        avail.waking = true;
        assert_eq!(
            avail.notice(Some(&Notice::Retrying(Fault::Computer))),
            Some(AvailabilityNotice::Waking)
        );
        avail.access = Access::Revoked;
        assert_eq!(
            avail.notice(Some(&Notice::Retrying(Fault::Cloud))),
            Some(AvailabilityNotice::Revoked)
        );
    }
}

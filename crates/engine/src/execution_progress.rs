//! Factual turn boundaries and how the host settles a command; admission and
//! provider text are separate concerns.
use crate::EngineError;
use std::sync::Arc;
use zuse_doc::SessionCommandStatus;
pub use zuse_protocol::failure_class::FailureClass;

/// Where a command's turn stands. A failed or unknown turn always says why,
/// as a class: the provider's text never leaves the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    WaitingInput,
    Completed,
    Cancelled,
    Failed(FailureClass),
    OutcomeUnknown(FailureClass),
}
#[derive(Clone, Debug)]
pub struct Fact {
    pub chat_id: String,
    pub message_id: String,
    pub command_id: Option<String>,
    pub assistant_message_id: Option<String>,
    pub state: State,
    pub at: i64,
}
pub type Observer = Arc<dyn Fn(&Fact) -> Result<(), EngineError> + Send + Sync>;

/// How the host settled a drained command. The chat's document records its
/// status and resolution, which other devices and older engines read; the
/// execution observer gets its turn fact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// It ran: a turn started, or a control or answer applied.
    Applied,
    /// A prompt sent before a Stop that has already acted. It stays in the
    /// transcript, unrun.
    CancelledByStop,
    /// A cloud run its bound Stop reached before it started.
    CancelledByBoundStop,
    /// Parked in the queue until the running turn ends.
    HeldUntilTurnEnd,
    /// Parked in the queue until the agent's update finishes.
    HeldForAgentUpdate,
    /// Parked in the queue until a budget allows another turn.
    HeldForBudget,
    /// A steer with no live turn to join, run as a new turn.
    QueuedAsNewTurn,
    /// An answer whose run died under the question, run as a new turn.
    AnsweredAsNewTurn,
    /// Refused or failed; the text says why and is classified for the fact.
    Rejected(String),
    /// Taken but never settled before the computer was interrupted. It never
    /// runs again on its own.
    Unknown,
    /// A mailbox admission whose receipt could not be persisted.
    AdmissionNotPersisted,
    Expired,
    Superseded,
}
impl Outcome {
    pub(crate) fn rejected(why: impl Into<String>) -> Self {
        Self::Rejected(why.into())
    }
    pub(crate) fn status(&self) -> SessionCommandStatus {
        match self {
            Self::Applied
            | Self::CancelledByStop
            | Self::CancelledByBoundStop
            | Self::HeldUntilTurnEnd
            | Self::HeldForAgentUpdate
            | Self::HeldForBudget
            | Self::QueuedAsNewTurn
            | Self::AnsweredAsNewTurn => SessionCommandStatus::Applied,
            Self::Rejected(_) | Self::Unknown => SessionCommandStatus::Rejected,
            Self::AdmissionNotPersisted => SessionCommandStatus::Cancelled,
            Self::Expired => SessionCommandStatus::Expired,
            Self::Superseded => SessionCommandStatus::Superseded,
        }
    }
    /// The resolution the document records. Other devices read these
    /// strings; never reword one.
    pub(crate) fn resolution(&self) -> Option<&str> {
        Some(match self {
            Self::Applied | Self::Expired | Self::Superseded => return None,
            Self::CancelledByStop => "cancelled by the Stop sent after it",
            Self::CancelledByBoundStop => "cancelled by the authority-bound Stop",
            Self::HeldUntilTurnEnd => "held until the turn ends",
            Self::HeldForAgentUpdate => "held until the agent update finishes",
            Self::HeldForBudget => "held until the budget allows it",
            Self::QueuedAsNewTurn => "queued as new turn",
            Self::AnsweredAsNewTurn => "answered as new turn",
            Self::Rejected(why) => why,
            Self::Unknown => {
                "Outcome unknown after computer interruption. This command will not run again automatically."
            }
            Self::AdmissionNotPersisted => "mailbox admission could not be persisted",
        })
    }
    /// The turn fact this outcome reports. `model`: the command carries a
    /// message for the agent (Run, Steer), whose running turn the sessions
    /// engine reports itself; any other command completes when it applies.
    pub(crate) fn fact(&self, model: bool) -> Option<State> {
        Some(match self {
            Self::CancelledByStop
            | Self::CancelledByBoundStop
            | Self::AdmissionNotPersisted
            | Self::Expired
            | Self::Superseded => State::Cancelled,
            Self::Rejected(why) => State::Failed(FailureClass::classify(why)),
            Self::Unknown => State::OutcomeUnknown(FailureClass::Unknown),
            _ if model => return None,
            _ => State::Completed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Resolutions other devices and older engines read back: a remote
    /// quarantine check, the "Outcome unknown" prefix, the automation run's
    /// failure text.
    #[test]
    fn resolutions_keep_their_wire_text() {
        for (outcome, text) in [
            (
                Outcome::CancelledByStop,
                Some("cancelled by the Stop sent after it"),
            ),
            (
                Outcome::CancelledByBoundStop,
                Some("cancelled by the authority-bound Stop"),
            ),
            (Outcome::HeldUntilTurnEnd, Some("held until the turn ends")),
            (
                Outcome::HeldForAgentUpdate,
                Some("held until the agent update finishes"),
            ),
            (Outcome::QueuedAsNewTurn, Some("queued as new turn")),
            (Outcome::AnsweredAsNewTurn, Some("answered as new turn")),
            (
                Outcome::Unknown,
                Some(
                    "Outcome unknown after computer interruption. This command will not run again automatically.",
                ),
            ),
            (
                Outcome::AdmissionNotPersisted,
                Some("mailbox admission could not be persisted"),
            ),
            (Outcome::Applied, None),
            (Outcome::Expired, None),
        ] {
            assert_eq!(outcome.resolution(), text, "{outcome:?}");
        }
    }

    /// A Stop's cancellation is a cancelled turn, never a completed or failed
    /// one, and a refusal names its class rather than its text.
    #[test]
    fn outcomes_report_the_turn_fact_their_status_means() {
        for (outcome, model, fact) in [
            (Outcome::CancelledByBoundStop, true, Some(State::Cancelled)),
            (Outcome::CancelledByStop, true, Some(State::Cancelled)),
            (Outcome::Applied, true, None),
            (Outcome::HeldUntilTurnEnd, true, None),
            (Outcome::Applied, false, Some(State::Completed)),
            (Outcome::AnsweredAsNewTurn, false, Some(State::Completed)),
            (
                Outcome::rejected("API Error: 529 overloaded"),
                true,
                Some(State::Failed(FailureClass::ModelCapacity)),
            ),
            (
                Outcome::rejected("no running background task to stop"),
                false,
                Some(State::Failed(FailureClass::Unknown)),
            ),
            (
                Outcome::Unknown,
                true,
                Some(State::OutcomeUnknown(FailureClass::Unknown)),
            ),
            (Outcome::Superseded, true, Some(State::Cancelled)),
        ] {
            assert_eq!(outcome.fact(model), fact, "{outcome:?} model={model}");
            if let Some(State::Failed(_) | State::OutcomeUnknown(_)) = fact {
                assert_eq!(outcome.status(), SessionCommandStatus::Rejected);
            }
        }
    }
}

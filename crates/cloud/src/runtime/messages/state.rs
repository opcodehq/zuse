//! What a message is doing, derived from its stored facts.
use super::held;
use zuse_protocol::messages::{MessageState, held as reasons};

/// The latest attempt to run a message, as stored.
#[derive(Clone, Copy, Debug)]
pub(super) struct Attempt<'a> {
    pub state: &'a str,
    pub delivered: bool,
    pub code: Option<&'a str>,
}
/// Everything the state follows from.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Facts<'a> {
    /// The message row's state. `None` for a message from before every
    /// message had one: only its attempt is known.
    pub row: Option<&'a str>,
    pub held: Option<&'a str>,
    pub editing: bool,
    /// An earlier message of the conversation still waits.
    pub behind: bool,
    /// The conversation has a turn that has not ended.
    pub turn_running: bool,
    pub attempt: Option<Attempt<'a>>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shown {
    pub state: MessageState,
    pub held: Option<&'static str>,
    pub waiting_for_person: bool,
}

pub(super) fn state_of(facts: &Facts) -> Shown {
    let at = |state| Shown {
        state,
        held: None,
        waiting_for_person: false,
    };
    let held = |reason| Shown {
        held: Some(reason),
        ..at(MessageState::Held)
    };
    match facts.row {
        Some("deleted") => return at(MessageState::Cancelled),
        Some("carried") => return held(reasons::MOVING),
        Some("queued") => {
            return if facts.editing {
                held(reasons::BEING_EDITED)
            } else if facts.behind {
                held(reasons::EARLIER_MESSAGE)
            } else if let Some(reason) = facts.held.and_then(held::reason) {
                held(reason)
            } else if facts.turn_running {
                held(reasons::TURN_RUNNING)
            } else {
                at(MessageState::Accepted)
            };
        }
        _ => {}
    }
    let Some(attempt) = facts.attempt else {
        return at(MessageState::Accepted);
    };
    match attempt.state {
        "queued" if attempt.delivered => at(MessageState::Delivered),
        // Sealed, but the computer's agent has to update before it takes it,
        // or the computer did not start for it.
        "queued" => attempt
            .code
            .or(facts.held)
            .and_then(held::reason)
            .map_or(at(MessageState::Accepted), held),
        "starting" => at(MessageState::Delivered),
        "running" => at(MessageState::Started),
        "waiting-input" => Shown {
            waiting_for_person: true,
            ..at(MessageState::Started)
        },
        "completed" => at(MessageState::Finished),
        "failed" => at(MessageState::Failed),
        "cancelled" => at(MessageState::Cancelled),
        "outcome-unknown" => at(MessageState::Interrupted),
        _ => at(MessageState::Other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MessageState::*;

    /// Every combination of stored facts has exactly the state its rule says:
    /// the message row decides while it waits, its attempt decides after.
    #[test]
    fn every_combination_of_facts_has_one_state() {
        let rows = [
            None,
            Some("queued"),
            Some("claimed"),
            Some("deleted"),
            Some("carried"),
        ];
        let attempts = [
            ("queued", Accepted),
            ("starting", Delivered),
            ("running", Started),
            ("waiting-input", Started),
            ("completed", Finished),
            ("failed", Failed),
            ("cancelled", Cancelled),
            ("outcome-unknown", Interrupted),
        ];
        let mut seen = 0;
        for row in rows {
            for code in [None, Some("computer_runtime_restarting")] {
                for bits in 0..16u8 {
                    let on = |bit: u8| bits & (1 << bit) != 0;
                    let (editing, behind, turn_running, delivered) = (on(0), on(1), on(2), on(3));
                    let states = attempts.iter().map(|(s, e)| Some((*s, *e)));
                    for attempt in std::iter::once(None).chain(states) {
                        seen += 1;
                        let facts = Facts {
                            row,
                            held: code,
                            editing,
                            behind,
                            turn_running,
                            attempt: attempt.map(|(state, _)| Attempt {
                                state,
                                delivered,
                                code,
                            }),
                        };
                        let shown = state_of(&facts);
                        let (state, held) = match (row, attempt) {
                            (Some("deleted"), _) => (Cancelled, None),
                            (Some("carried"), _) => (Held, Some("moving-to-another-computer")),
                            (Some("queued"), _) if editing => (Held, Some("being-edited")),
                            (Some("queued"), _) if behind => (Held, Some("earlier-message")),
                            (Some("queued"), _) if code.is_some() => {
                                (Held, Some("computer-restarting"))
                            }
                            (Some("queued"), _) if turn_running => (Held, Some("turn-running")),
                            (_, None) | (Some("queued"), _) => (Accepted, None),
                            (_, Some(("queued", _))) if delivered => (Delivered, None),
                            (_, Some(("queued", _))) if code.is_some() => {
                                (Held, Some("computer-restarting"))
                            }
                            (_, Some((_, state))) => (state, None),
                        };
                        assert_eq!((shown.state, shown.held), (state, held), "{facts:?}");
                        assert_eq!(
                            shown.waiting_for_person,
                            state == Started && attempt.unwrap().0 == "waiting-input",
                            "{facts:?}"
                        );
                    }
                }
            }
        }
        assert_eq!(seen, 5 * 2 * 16 * 9);
    }

    #[test]
    fn a_stored_state_this_server_does_not_know_shows_as_sent() {
        let facts = Facts {
            row: Some("claimed"),
            attempt: Some(Attempt {
                state: "from-a-newer-server",
                delivered: false,
                code: None,
            }),
            ..Facts::default()
        };
        assert_eq!(state_of(&facts).state, Other);
    }
}

//! The loop's transitions, free of I/O: what happens next is decided here and
//! only here. [`super::ReviewLoops`] observes the chats and carries it out.
use serde::{Deserialize, Serialize};
use zuse_protocol::review_loop::ReviewState;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Stage {
    /// Waiting for the writer to change something.
    #[default]
    Idle,
    /// The writer finished a turn; its diff decides whether a review starts.
    Checking,
    /// The reviewer has the change.
    Reviewing,
    /// The findings wait until the writer's chat is free.
    Returning,
    /// The writer has the findings.
    Fixing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Event {
    /// The writer completed a turn; `answers_findings` when that turn was the
    /// loop's own hand-back rather than something the person asked for.
    TurnDone {
        answers_findings: bool,
    },
    /// The finished turn's diff.
    Diff {
        changed: bool,
    },
    Reviewed {
        blocking: bool,
    },
    /// The reviewer failed or answered with nothing usable.
    ReviewFailed,
    /// The findings went to the writer.
    Returned,
    /// The person wrote to the writer's chat.
    PersonWrote,
    /// The person stopped the loop, the review or the fix.
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    None,
    /// Capture the turn's diff.
    ReadDiff,
    /// Send the change to the reviewer.
    Review,
    /// Keep the findings for the writer; they go out once its chat is free.
    HandBack,
    /// The loop ends; the round's row says how.
    End(ReviewState),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Position {
    pub stage: Stage,
    /// The round being checked, reviewed or fixed; the last one while idle.
    pub round: u32,
}

/// An event that doesn't apply to the current stage changes nothing.
pub(super) fn step(at: Position, max_rounds: u32, event: Event) -> (Position, Action) {
    use Stage::{Checking, Fixing, Idle, Returning, Reviewing};
    let to = |stage, round| Position { stage, round };
    let end = |state| (to(Idle, at.round), Action::End(state));
    match (at.stage, event) {
        // A stopped loop's last fix is not a change to review afresh.
        (
            Idle,
            Event::TurnDone {
                answers_findings: true,
            },
        ) => (at, Action::None),
        (Idle, Event::TurnDone { .. }) => (to(Checking, 1), Action::ReadDiff),
        (
            Fixing,
            Event::TurnDone {
                answers_findings: true,
            },
        ) => (to(Checking, at.round + 1), Action::ReadDiff),
        (Fixing, Event::TurnDone { .. }) => (to(Checking, 1), Action::ReadDiff),

        (Checking, Event::Diff { changed: true }) => (to(Reviewing, at.round), Action::Review),
        // Nothing changed: no review. After findings, they are left standing.
        (Checking, Event::Diff { changed: false }) if at.round > 1 => {
            (to(Idle, at.round - 1), Action::End(ReviewState::CapReached))
        }
        (Checking, Event::Diff { .. }) => (to(Idle, 0), Action::None),
        (Checking, Event::PersonWrote | Event::Stop) => (to(Idle, 0), Action::None),

        (Reviewing, Event::Reviewed { blocking: false }) => end(ReviewState::Clean),
        (Reviewing, Event::Reviewed { blocking: true }) if at.round >= max_rounds => {
            end(ReviewState::CapReached)
        }
        (Reviewing, Event::Reviewed { .. }) => (to(Returning, at.round), Action::HandBack),
        (Reviewing, Event::ReviewFailed) => end(ReviewState::Failed),
        (Reviewing | Returning, Event::PersonWrote) => end(ReviewState::Interrupted),
        (Reviewing | Returning, Event::Stop) => end(ReviewState::Stopped),

        (Returning, Event::Returned) => (to(Fixing, at.round), Action::None),
        // The row already says what happened: the findings were sent.
        (Fixing, Event::PersonWrote | Event::Stop) => (to(Idle, at.round), Action::None),

        _ => (at, Action::None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `events` from idle and returns the actions taken.
    fn run(max_rounds: u32, events: &[Event]) -> (Position, Vec<Action>) {
        let mut at = Position::default();
        let actions = events
            .iter()
            .map(|event| {
                let (next, action) = step(at, max_rounds, *event);
                at = next;
                action
            })
            .collect();
        (at, actions)
    }

    const ASKED: Event = Event::TurnDone {
        answers_findings: false,
    };
    const FIXED: Event = Event::TurnDone {
        answers_findings: true,
    };
    const CHANGED: Event = Event::Diff { changed: true };
    const SAME: Event = Event::Diff { changed: false };
    const FINDINGS: Event = Event::Reviewed { blocking: true };
    const CLEAN: Event = Event::Reviewed { blocking: false };
    const SENT: Event = Event::Returned;

    #[test]
    fn findings_go_back_until_a_round_is_clean() {
        let (at, actions) = run(3, &[ASKED, CHANGED, FINDINGS, SENT, FIXED, CHANGED, CLEAN]);
        assert_eq!(
            actions,
            [
                Action::ReadDiff,
                Action::Review,
                Action::HandBack,
                Action::None,
                Action::ReadDiff,
                Action::Review,
                Action::End(ReviewState::Clean)
            ]
        );
        assert_eq!((at.stage, at.round), (Stage::Idle, 2));
    }

    #[test]
    fn the_last_round_never_hands_back() {
        let (at, actions) = run(1, &[ASKED, CHANGED, FINDINGS]);
        assert_eq!(actions[2], Action::End(ReviewState::CapReached));
        assert_eq!(at.stage, Stage::Idle);
    }

    #[test]
    fn a_turn_without_changes_is_not_reviewed() {
        assert_eq!(run(2, &[ASKED, SAME]).1[1], Action::None);
        let (at, actions) = run(3, &[ASKED, CHANGED, FINDINGS, SENT, FIXED, SAME]);
        assert_eq!(actions[5], Action::End(ReviewState::CapReached));
        assert_eq!((at.stage, at.round), (Stage::Idle, 1));
    }

    #[test]
    fn a_persons_message_ends_the_review_and_starts_over_at_round_one() {
        let (at, actions) = run(3, &[ASKED, CHANGED, Event::PersonWrote, ASKED, CHANGED]);
        assert_eq!(actions[2], Action::End(ReviewState::Interrupted));
        assert_eq!((at.stage, at.round), (Stage::Reviewing, 1));
        // During a fix the person's turn replaces it.
        let (at, _) = run(3, &[ASKED, CHANGED, FINDINGS, SENT, ASKED]);
        assert_eq!((at.stage, at.round), (Stage::Checking, 1));
    }

    #[test]
    fn stopping_ends_every_stage_and_the_running_fix_starts_nothing() {
        for events in [
            &[ASKED][..],
            &[ASKED, CHANGED],
            &[ASKED, CHANGED, FINDINGS],
            &[ASKED, CHANGED, FINDINGS, SENT],
        ] {
            let (at, _) = run(3, &[events, &[Event::Stop]].concat());
            assert_eq!(at.stage, Stage::Idle);
        }
        let (at, actions) = run(3, &[ASKED, CHANGED, FINDINGS, SENT, Event::Stop, FIXED]);
        assert_eq!(actions[4..], [Action::None, Action::None]);
        assert_eq!(at.stage, Stage::Idle);
    }

    #[test]
    fn findings_that_were_not_sent_yet_end_with_the_round() {
        for (event, state) in [
            (Event::PersonWrote, ReviewState::Interrupted),
            (Event::Stop, ReviewState::Stopped),
        ] {
            let (at, actions) = run(3, &[ASKED, CHANGED, FINDINGS, event]);
            assert_eq!(actions[3], Action::End(state));
            assert_eq!((at.stage, at.round), (Stage::Idle, 1));
        }
    }

    #[test]
    fn a_failed_review_ends_the_loop() {
        let (_, actions) = run(2, &[ASKED, CHANGED, Event::ReviewFailed]);
        assert_eq!(actions[2], Action::End(ReviewState::Failed));
    }
}

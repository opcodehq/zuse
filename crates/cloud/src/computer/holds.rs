//! The one answer to "is this computer in use, and until when".
//!
//! A turn waiting for a person has no field here, so it cannot hold a
//! computer awake (COST-02), and every hold ends (COST-04, 15, 16).
use super::record::Millis;
use serde::{Deserialize, Serialize};

const MINUTE: Millis = 60_000;
const HOUR: Millis = 60 * MINUTE;

/// What is going on in a computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Work {
    pub last_activity: Millis,
    /// A turn that is working. One that waits for a person is not here.
    pub turn: Option<Span>,
    pub background: Option<Span>,
    /// When the oldest message the runtime has not taken was admitted.
    pub undelivered_since: Option<Millis>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Span {
    pub started: Millis,
    pub progress: Millis,
}

/// How long each kind of work may hold a computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The account's idle time.
    pub idle: Millis,
    pub turn_stall: Millis,
    pub turn_max: Millis,
    pub background_stall: Millis,
    pub background_max: Millis,
    pub undelivered_max: Millis,
}
impl Limits {
    pub fn with_idle(idle: Millis) -> Self {
        Self {
            idle,
            turn_stall: 20 * MINUTE,
            turn_max: 8 * HOUR,
            background_stall: 30 * MINUTE,
            background_max: 8 * HOUR,
            undelivered_max: HOUR,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldReason {
    RecentActivity,
    WorkingTurn,
    BackgroundWork,
    UndeliveredMessage,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    None,
    Until(Millis, HoldReason),
}

/// The latest time any work holds the computer to, or `None` when it may
/// sleep now.
pub fn holds(work: &Work, limits: &Limits, now: Millis) -> Hold {
    // A clock ahead of ours cannot stretch a hold.
    let past = |at: Millis| at.min(now);
    let span = |span: Span, stall: Millis, max: Millis| {
        past(span.progress)
            .saturating_add(stall)
            .min(past(span.started).saturating_add(max))
    };
    [
        Some((
            past(work.last_activity).saturating_add(limits.idle),
            HoldReason::RecentActivity,
        )),
        work.turn.map(|turn| {
            (
                span(turn, limits.turn_stall, limits.turn_max),
                HoldReason::WorkingTurn,
            )
        }),
        work.background.map(|background| {
            (
                span(background, limits.background_stall, limits.background_max),
                HoldReason::BackgroundWork,
            )
        }),
        work.undelivered_since.map(|since| {
            (
                past(since).saturating_add(limits.undelivered_max),
                HoldReason::UndeliveredMessage,
            )
        }),
    ]
    .into_iter()
    .flatten()
    .filter(|(until, _)| *until > now)
    .max_by_key(|(until, _)| *until)
    .map_or(Hold::None, |(until, reason)| Hold::Until(until, reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Millis = 1_766_400_000_000;

    /// The shapes production facts take: a turn waiting for a person arrives
    /// as `turn: None`, whatever else is recorded about it.
    #[test]
    fn a_turn_waiting_for_a_person_never_holds_a_computer_awake() {
        let limits = Limits::with_idle(5 * MINUTE);
        // The question was asked an hour ago; nothing has happened since.
        let waiting = Work {
            last_activity: NOW - HOUR,
            ..Work::default()
        };
        assert_eq!(holds(&waiting, &limits, NOW), Hold::None);
        // A fact that tries to say so is not a hold either: it has no name
        // for it, and unknown fields are ignored.
        let said: Work = serde_json::from_value(serde_json::json!({
            "lastActivity": NOW - HOUR, "waitingForAnswer": {"since": NOW - HOUR}
        }))
        .unwrap();
        assert_eq!(said, waiting);
    }

    #[test]
    fn every_hold_ends_even_when_its_work_never_stops_reporting_progress() {
        let limits = Limits::with_idle(5 * MINUTE);
        let ceiling = [
            limits.idle,
            limits.turn_max,
            limits.background_max,
            limits.undelivered_max,
        ]
        .into_iter()
        .max()
        .unwrap();
        let always = Span {
            started: NOW,
            progress: NOW,
        };
        for bits in 0..8u8 {
            let mut at = NOW;
            // Progress is reported every minute, for two days.
            while at < NOW + 48 * HOUR {
                let beating = Span {
                    progress: at,
                    ..always
                };
                let work = Work {
                    last_activity: NOW,
                    turn: (bits & 1 != 0).then_some(beating),
                    background: (bits & 2 != 0).then_some(beating),
                    undelivered_since: (bits & 4 != 0).then_some(NOW),
                };
                if let Hold::Until(until, reason) = holds(&work, &limits, at) {
                    assert!(until > at);
                    assert!(until <= NOW + ceiling, "{reason:?} outlives its maximum");
                }
                at += MINUTE;
            }
        }
    }

    #[test]
    fn work_that_stops_making_progress_lets_go_before_its_maximum() {
        let limits = Limits::with_idle(5 * MINUTE);
        let work = Work {
            last_activity: NOW - HOUR,
            turn: Some(Span {
                started: NOW - HOUR,
                progress: NOW - 19 * MINUTE,
            }),
            ..Work::default()
        };
        assert_eq!(
            holds(&work, &limits, NOW),
            Hold::Until(NOW + MINUTE, HoldReason::WorkingTurn)
        );
        assert_eq!(holds(&work, &limits, NOW + MINUTE), Hold::None);
    }

    #[test]
    fn a_clock_ahead_of_ours_cannot_stretch_a_hold() {
        let limits = Limits::with_idle(5 * MINUTE);
        let work = Work {
            last_activity: NOW + 100 * HOUR,
            ..Work::default()
        };
        assert_eq!(
            holds(&work, &limits, NOW),
            Hold::Until(NOW + limits.idle, HoldReason::RecentActivity)
        );
    }
}

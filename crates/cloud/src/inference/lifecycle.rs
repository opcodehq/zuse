//! A managed request's lifecycle: its states, the moves between them, and the
//! deadlines that bound each phase. Storage applies these moves; it never
//! chooses them.
use std::time::Duration;

use crate::billing::native::MODEL_HOLD_MS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum State {
    /// Admitted; the credit reservation has not returned yet.
    Reserving,
    /// The reservation call failed ambiguously; a hold may exist.
    ReservationUnknown,
    /// Maintenance fenced an abandoned request; it can never dispatch.
    AdmissionRetired,
    Dispatching,
    Streaming,
    /// Usage is recorded and within the reservation; the charge is pending.
    Settling,
    /// Nothing will be charged; the hold is being returned.
    Releasing,
    Settled,
    Released,
    /// Usage is missing or above the reservation; never charged automatically.
    Reconciliation,
}

use State::*;

impl State {
    pub const ALL: [State; 10] = [
        Reserving,
        ReservationUnknown,
        AdmissionRetired,
        Dispatching,
        Streaming,
        Settling,
        Releasing,
        Settled,
        Released,
        Reconciliation,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Reserving => "reserving",
            ReservationUnknown => "reservation_unknown",
            AdmissionRetired => "admission_retired",
            Dispatching => "dispatching",
            Streaming => "streaming",
            Settling => "settling",
            Releasing => "releasing",
            Settled => "settled",
            Released => "released",
            Reconciliation => "reconciliation",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.as_str() == value)
    }

    pub fn is_final(self) -> bool {
        matches!(self, Settled | Released)
    }

    /// Work that may still reach upstream, and so holds one of the account's
    /// concurrent request slots. Stalled accounting does not.
    #[cfg(test)]
    pub fn is_active(self) -> bool {
        matches!(self, Reserving | Dispatching | Streaming)
    }

    /// The states from which this one may be entered. A state listing itself
    /// makes retrying the move harmless.
    pub fn predecessors(self) -> &'static [State] {
        match self {
            Reserving => &[],
            ReservationUnknown => &[Reserving],
            Dispatching => &[Reserving],
            Streaming => &[Dispatching],
            Reconciliation => &[Dispatching, Streaming, Reconciliation],
            Settling => &[Dispatching, Streaming, Reconciliation, Settling],
            Releasing => &[Dispatching, Reconciliation, Releasing],
            AdmissionRetired => &[
                Reserving,
                ReservationUnknown,
                Dispatching,
                Streaming,
                Reconciliation,
                AdmissionRetired,
            ],
            Settled => &[Settling, Settled],
            Released => &[
                Reserving,
                ReservationUnknown,
                AdmissionRetired,
                Settling,
                Releasing,
                Released,
            ],
        }
    }

    #[cfg(test)]
    pub fn may_follow(self, from: State) -> bool {
        self.predecessors().contains(&from)
    }

    pub fn predecessor_names(self) -> Vec<&'static str> {
        self.predecessors().iter().map(|s| s.as_str()).collect()
    }
}

/// SQL membership for the in-flight states. Kept literal so the partial index
/// in the migration matches it; a test holds the three in agreement.
pub(super) const ACTIVE_SQL: &str = "('reserving','dispatching','streaming')";

/// Requests an account may have in flight at once.
pub(super) const ACTIVE_LIMIT: i64 = 4;
/// Admissions an account may make per minute.
pub(super) const ADMISSIONS_PER_MINUTE: i64 = 60;

/// The longest silence tolerated between upstream bytes.
pub(super) const READ_IDLE: Duration = Duration::from_secs(120);
/// The longest the relay waits for its consumer to take a chunk. Generous:
/// a computer busy starting up or a slow socket must still get the whole
/// reply. Past it the consumer counts as gone and upstream is cancelled.
pub(crate) const CONSUMER_IDLE: Duration = Duration::from_secs(120);
/// The longest a single upstream generation may stream.
pub(super) const STREAM_DEADLINE: Duration = Duration::from_secs(15 * 60);
/// Maintenance leaves a request alone until it can no longer be streaming.
pub(super) const RECOVERY_GRACE_MS: i64 = STREAM_DEADLINE.as_millis() as i64 + 60_000;
/// The credit hold's lifetime. Verified usage must settle within it.
pub(super) const HOLD_MS: i64 = MODEL_HOLD_MS;
/// A retired admission whose reservation never arrived cannot gain one after
/// this, because the wallet expires holds after [`HOLD_MS`].
pub(super) const ABANDON_MS: i64 = 2 * HOLD_MS;

const _: () = assert!(RECOVERY_GRACE_MS < HOLD_MS);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_final_states_are_terminal() {
        for state in State::ALL {
            assert_eq!(State::parse(state.as_str()), Some(state));
            if state.is_final() {
                // Only a retry of the same outcome may touch a closed request.
                for next in State::ALL.into_iter().filter(|next| *next != state) {
                    assert!(!next.may_follow(state), "{next:?} reopened {state:?}");
                }
            }
        }
    }

    #[test]
    fn only_dispatch_admits_generation_and_retirement_fences_it() {
        let enters_upstream: Vec<_> = State::ALL
            .into_iter()
            .filter(|s| s.may_follow(Reserving) && !s.is_final())
            .collect();
        assert_eq!(
            enters_upstream,
            [ReservationUnknown, AdmissionRetired, Dispatching]
        );
        assert!(!Dispatching.may_follow(AdmissionRetired));
        assert!(!Streaming.may_follow(AdmissionRetired));
    }

    #[test]
    fn missing_or_excess_usage_is_never_charged_without_settling() {
        assert!(!Settled.may_follow(Reconciliation));
        assert!(!Settled.may_follow(Streaming));
        assert!(Settling.may_follow(Reconciliation));
    }

    #[test]
    fn stalled_accounting_frees_the_account_slot() {
        let active: Vec<_> = State::ALL.into_iter().filter(|s| s.is_active()).collect();
        let sql = format!(
            "({})",
            active
                .iter()
                .map(|s| format!("'{}'", s.as_str()))
                .collect::<Vec<_>>()
                .join(",")
        );
        assert_eq!(sql, ACTIVE_SQL);
        assert!(!Reconciliation.is_active());
        assert!(
            super::super::MIGRATION.contains(&format!("WHERE state IN {ACTIVE_SQL}")),
            "the active-request index must match ACTIVE_SQL"
        );
    }

    #[test]
    fn migration_accepts_exactly_these_states() {
        let check = State::ALL
            .iter()
            .map(|s| format!("'{}'", s.as_str()))
            .collect::<Vec<_>>()
            .join(",");
        assert!(super::super::MIGRATION.contains(&format!("CHECK(state IN ({check}))")));
    }
}

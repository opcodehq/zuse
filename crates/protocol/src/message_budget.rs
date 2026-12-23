//! How long an app keeps trying to hand a message over before it says so.
//! The desktop engine, the hosted engine and the phones share these numbers.
use std::time::Duration;

/// An attempt with no answer by then counts as unanswered and goes again.
pub const ATTEMPT: Duration = Duration::from_secs(20);
/// Time spent online without a confirmation before a message shows as not
/// sent. Time without a connection never counts.
pub const CONFIRM: Duration = Duration::from_secs(60);
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LONGEST_WAIT: Duration = Duration::from_secs(5);

/// The wait before automatic attempt `retry` (1-based): 0.5 s, doubling to
/// 5 s. A connection that comes back ends it early.
pub fn backoff(retry: u32) -> Duration {
    (FIRST_WAIT * (1 << retry.saturating_sub(1).min(4))).min(LONGEST_WAIT)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn waits_double_up_to_five_seconds() {
        let waits: Vec<_> = (1..=6).map(|n| backoff(n).as_millis()).collect();
        assert_eq!(waits, [500, 1000, 2000, 4000, 5000, 5000]);
        assert_eq!(backoff(u32::MAX), LONGEST_WAIT);
    }
}

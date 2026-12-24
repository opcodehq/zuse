//! When a live stream is reopened, and when its absence is worth a word.
use std::time::{Duration, Instant};

use gpui::SharedString;

/// Reconnecting usually takes one or two attempts. Ten seconds also outlasts the
/// five-second pauses an engine takes after a failed dial or account refresh, so
/// one of those stays invisible too.
pub(super) const NOTICE_AFTER: Duration = Duration::from_secs(10);
const FIRST_RETRY: Duration = Duration::from_millis(250);
/// Well under [`NOTICE_AFTER`], so waiting for the next attempt never shows the notice.
const LAST_RETRY: Duration = Duration::from_secs(5);
/// A stream that ends sooner than this never settled, so the backoff continues.
const SETTLED: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct StreamHealth {
    attempts: u32,
    receiving_since: Option<Instant>,
    down_since: Option<Instant>,
    reason: SharedString,
    shown: bool,
}

impl StreamHealth {
    /// The stream ended or was refused. Returns the wait before the next attempt.
    pub(super) fn failed(&mut self, reason: SharedString, now: Instant) -> Duration {
        if self
            .receiving_since
            .take()
            .is_some_and(|since| now.duration_since(since) >= SETTLED)
        {
            self.attempts = 0;
        }
        self.missing(reason, now);
        let wait = FIRST_RETRY.saturating_mul(1 << self.attempts.min(16));
        self.attempts += 1;
        wait.min(LAST_RETRY)
    }

    /// Nothing usable is arriving, whether or not the stream is open. Returns
    /// whether a visible notice changed.
    pub(super) fn missing(&mut self, reason: SharedString, now: Instant) -> bool {
        self.down_since.get_or_insert(now);
        let changed = self.shown && self.reason != reason;
        self.reason = reason;
        changed
    }

    /// The lost connection is back, so earlier failures say nothing about the next attempt.
    pub(super) fn reconnected(&mut self) {
        self.attempts = 0;
    }

    /// A frame arrived. Returns whether a visible notice went away.
    pub(super) fn received(&mut self, now: Instant) -> bool {
        self.receiving_since.get_or_insert(now);
        self.down_since = None;
        std::mem::take(&mut self.shown)
    }

    /// Show the notice once the stream has been down long enough.
    /// Returns whether it just appeared.
    pub(super) fn reveal(&mut self, now: Instant) -> bool {
        let due = self
            .down_since
            .is_some_and(|since| now.duration_since(since) >= NOTICE_AFTER);
        due && !std::mem::replace(&mut self.shown, true)
    }

    pub(super) fn is_down(&self) -> bool {
        self.down_since.is_some()
    }

    /// Why the stream is down, while that is shown.
    pub(super) fn notice(&self) -> Option<SharedString> {
        self.shown.then(|| self.reason.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_short_interruption_is_never_shown() {
        let start = Instant::now();
        let mut health = StreamHealth::default();
        health.received(start);
        assert_eq!(health.failed("ended".into(), start + SECOND), FIRST_RETRY);
        assert!(!health.reveal(start + 5 * SECOND));
        assert!(!health.received(start + 6 * SECOND));
        // A timer left over from that interruption finds nothing to show.
        assert!(!health.reveal(start + 60 * SECOND));
        assert_eq!(health.notice(), None);
    }

    #[test]
    fn a_lasting_interruption_keeps_its_notice_until_a_frame_arrives() {
        let start = Instant::now();
        let mut health = StreamHealth::default();
        health.failed("ended".into(), start);
        assert!(health.reveal(start + NOTICE_AFTER));
        // Later attempts update the reason and never hide the notice.
        for (attempt, reason) in ["Thread not found.", "ended", "Thread not found."]
            .into_iter()
            .enumerate()
        {
            let now = start + NOTICE_AFTER + SECOND * attempt as u32;
            health.failed(reason.into(), now);
            assert!(!health.reveal(now), "it appears once");
            assert_eq!(health.notice(), Some(reason.into()));
        }
        assert!(health.received(start + 60 * SECOND));
        assert_eq!(health.notice(), None);
    }

    #[test]
    fn attempts_back_off_until_a_stream_settles() {
        let start = Instant::now();
        let mut health = StreamHealth::default();
        let waits: Vec<_> = (0..7)
            .map(|_| health.failed("ended".into(), start).as_millis())
            .collect();
        assert_eq!(waits, [250, 500, 1000, 2000, 4000, 5000, 5000]);
        // One frame followed by another end is still the same trouble.
        health.received(start);
        assert_eq!(health.failed("ended".into(), start + SECOND), LAST_RETRY);
        health.received(start);
        assert_eq!(health.failed("ended".into(), start + SETTLED), FIRST_RETRY);
    }
}

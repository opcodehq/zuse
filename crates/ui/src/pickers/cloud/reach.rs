//! Whether the account's Cloud context has been read. A read that failed
//! (server busy, request timed out) says nothing about setup: the Run on row
//! says Cloud couldn't be reached and retries, and only the server's own
//! answer can say Cloud isn't ready.
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::cloud_destination::Reach;

/// Automatic retries after consecutive failed reads; then opening the
/// picker or clicking Retry reads again.
const BACKOFF: [Duration; 6] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(30),
    Duration::from_secs(30),
];

pub(super) const UNREACHABLE: &str = "Couldn't reach Zuse Cloud. Try again in a moment.";
pub(super) const LOADING: &str = "Zuse Cloud is still loading. Try again in a moment.";

/// Failed context reads in a row, kept until a read succeeds.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Failure {
    pub attempts: u32,
    /// When the next automatic read starts; `None` once the backoff is spent.
    pub retry_at: Option<Instant>,
}
impl Failure {
    pub fn after(previous: Option<&Failure>, now: Instant) -> Self {
        let attempts = previous.map_or(0, |failure| failure.attempts) + 1;
        Self {
            attempts,
            retry_at: BACKOFF.get(attempts as usize - 1).map(|delay| now + *delay),
        }
    }
}

/// The context's load state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ContextLoad<'a> {
    /// No answer yet: the first read, or a retry after a failure.
    Loading { retrying: bool },
    /// The server's answer (the latest, or the last one this account saw
    /// while a fresh read is in flight or failed).
    Loaded(&'a Value),
    /// The last read failed and no answer is known.
    Failed(&'a Failure),
}

pub(super) fn state<'a>(
    context: &'a Value,
    reading: bool,
    failure: Option<&'a Failure>,
) -> ContextLoad<'a> {
    if !context.is_null() {
        return ContextLoad::Loaded(context);
    }
    match failure {
        Some(failure) if !reading => ContextLoad::Failed(failure),
        failure => ContextLoad::Loading {
            retrying: failure.is_some(),
        },
    }
}

impl<'a> ContextLoad<'a> {
    /// What the Run on picker knows. `ready` is whether a new computer can
    /// start per the loaded context; a chat bound to a computer already
    /// knows where it runs.
    pub fn reach<'r>(&self, bound: bool, ready: Result<(), &'r str>) -> Reach<'r> {
        match self {
            _ if bound => Reach::Answered(ready),
            ContextLoad::Loaded(_) => Reach::Answered(ready),
            ContextLoad::Loading { .. } => Reach::Loading,
            ContextLoad::Failed(_) => Reach::Unreachable,
        }
    }

    /// Why a new computer can't start before the context is known, instead
    /// of claiming Cloud isn't set up.
    pub fn launch_error(&self) -> Option<&'static str> {
        match self {
            ContextLoad::Loaded(_) => None,
            ContextLoad::Loading { .. } => Some(LOADING),
            ContextLoad::Failed(_) => Some(UNREACHABLE),
        }
    }
}

/// The Cloud row while the context isn't known: a short state, detail in
/// the tooltip, and whether clicking it reads again.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PendingRow {
    pub meta: &'static str,
    pub tooltip: &'static str,
    pub retry: bool,
}

pub(super) fn pending_row(load: &ContextLoad) -> Option<PendingRow> {
    match load {
        ContextLoad::Loaded(_) => None,
        ContextLoad::Loading { .. } => Some(PendingRow {
            meta: "Connecting…",
            tooltip: "Reaching Zuse Cloud",
            retry: false,
        }),
        ContextLoad::Failed(failure) => Some(PendingRow {
            meta: "Unreachable · Retry",
            tooltip: if failure.retry_at.is_some() {
                "Couldn't reach Zuse Cloud. Retrying automatically; click to retry now."
            } else {
                "Couldn't reach Zuse Cloud. Click to retry."
            },
            retry: true,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn failed_read_shows_unreachable_with_retry_not_setup() {
        let now = Instant::now();
        let failure = Failure::after(None, now);
        let load = state(&Value::Null, false, Some(&failure));
        assert_eq!(load, ContextLoad::Failed(&failure));
        assert_eq!(load.reach(false, Err("not ready")), Reach::Unreachable);
        assert_eq!(load.launch_error(), Some(UNREACHABLE));
        let row = pending_row(&load).unwrap();
        assert_eq!(row.meta, "Unreachable · Retry");
        assert!(row.retry);
        assert!(!row.tooltip.contains("setup"));
    }

    #[test]
    fn retry_in_flight_is_a_quiet_loading_row() {
        let failure = Failure::after(None, Instant::now());
        let load = state(&Value::Null, true, Some(&failure));
        assert_eq!(load, ContextLoad::Loading { retrying: true });
        assert_eq!(load.reach(false, Err("not ready")), Reach::Loading);
        let row = pending_row(&load).unwrap();
        assert_eq!(row.meta, "Connecting…");
        assert!(!row.retry);
        assert_eq!(
            state(&Value::Null, true, None),
            ContextLoad::Loading { retrying: false }
        );
    }

    #[test]
    fn only_a_loaded_context_can_say_not_ready() {
        let context = json!({"computerCapabilities": {"providers": []}});
        let failure = Failure::after(None, Instant::now());
        // A known answer wins over a later failed refresh.
        let load = state(&context, false, Some(&failure));
        assert_eq!(load, ContextLoad::Loaded(&context));
        assert_eq!(
            load.reach(false, Err("not ready")),
            Reach::Answered(Err("not ready"))
        );
        assert_eq!(pending_row(&load), None);
        assert_eq!(load.launch_error(), None);
        // A chat bound to a computer already knows where it runs.
        let failed = state(&Value::Null, false, Some(&failure));
        assert_eq!(failed.reach(true, Ok(())), Reach::Answered(Ok(())));
    }

    #[test]
    fn retries_back_off_then_wait_for_the_user() {
        let now = Instant::now();
        let mut failure = Failure::after(None, now);
        assert_eq!(failure.retry_at, Some(now + Duration::from_secs(2)));
        failure = Failure::after(Some(&failure), now);
        assert_eq!(failure.retry_at, Some(now + Duration::from_secs(4)));
        for _ in 2..BACKOFF.len() {
            failure = Failure::after(Some(&failure), now);
        }
        assert_eq!(failure.attempts, BACKOFF.len() as u32);
        assert_eq!(failure.retry_at, Some(now + Duration::from_secs(30)));
        failure = Failure::after(Some(&failure), now);
        assert_eq!(failure.retry_at, None);
        let load = state(&Value::Null, false, Some(&failure));
        assert_eq!(
            pending_row(&load).unwrap().tooltip,
            "Couldn't reach Zuse Cloud. Click to retry."
        );
    }
}

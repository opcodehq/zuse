//! How long a goal has run, without the time it stood paused.
//!
//! A provider knows when a goal started, not how long it was paused, and a
//! resumed chat's new agent process knows less still. The goal stored with the
//! chat outlives both, so its clock is carried on from there.

use zuse_protocol::ThreadGoal;

const ACTIVE: &str = "active";

/// `next` as the provider reports it, with the clock `stored` had reached.
/// While a goal runs, `started_at` is when it would have started had it never
/// been paused.
pub(super) fn carry(stored: Option<&ThreadGoal>, mut next: ThreadGoal, now_ms: i64) -> ThreadGoal {
    // Without a start time the provider keeps the clock itself.
    let Some(reported) = next.started_at else {
        return next;
    };
    let Some(stored) = stored.filter(|stored| stored.objective == next.objective) else {
        return next;
    };
    let used_ms = |goal: &ThreadGoal| goal.time_used_seconds.map(|secs| secs as i64 * 1000);
    let resumed = if stored.status == ACTIVE {
        stored.started_at
    } else {
        used_ms(stored).map(|used| now_ms - used)
    };
    // The same words sent again as a new goal start later than the stored one.
    let started = resumed.map_or(reported, |resumed| resumed.max(reported));
    next.started_at = Some(started);
    if next.status != ACTIVE && next.time_used_seconds.is_some() {
        next.time_used_seconds = Some((now_ms - started).max(0) as u64 / 1000);
    }
    next
}

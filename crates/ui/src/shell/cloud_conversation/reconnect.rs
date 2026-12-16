//! Paces a cloud chat's own waits (saved-history reads, a watch that could
//! not open) and cuts them short when this machine wakes from sleep. The
//! controller owns every connection retry, and `state::connection_health`
//! decides what the user is told about it.
use std::time::{Duration, SystemTime};

/// How often a wait checks the wall clock for a sleep of the machine.
const TICK: Duration = Duration::from_secs(1);
/// A tick that lands this much later on the wall clock means the machine
/// slept (or its network was down long enough to stall it): try at once.
const WAKE_GAP: Duration = Duration::from_secs(5);

/// Whether a tick scheduled for `scheduled` took `wall` on the wall clock
/// because the machine slept in between.
fn woke(scheduled: Duration, wall: Option<Duration>) -> bool {
    wall.is_some_and(|wall| wall >= scheduled + WAKE_GAP)
}
/// Wait `delay` before the next attempt, ending early when the machine wakes
/// from sleep: its connection is worth trying again at once.
pub(super) async fn wait(executor: gpui::BackgroundExecutor, delay: Duration) {
    let mut left = delay;
    while !left.is_zero() {
        let tick = TICK.min(left);
        let started = SystemTime::now();
        executor.timer(tick).await;
        if woke(tick, started.elapsed().ok()) {
            return;
        }
        left = left.saturating_sub(tick);
    }
}

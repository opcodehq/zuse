//! What a cloud chat shows while its live connection to its computer (files,
//! terminal and the live transcript) is down. The controller owns every
//! retry; this only words the wait and paces saved-history reads. The chat
//! itself is saved on the server and its work keeps running on the computer
//! either way.
use std::time::{Duration, SystemTime};

/// The strip while the controller retries the computer's connection. It
/// never blames the computer: work keeps running there either way.
pub(super) const RECONNECTING: &str =
    "Reconnecting to the computer… The chat is saved and work keeps running there.";
/// A drop shorter than this shows nothing: most reconnect at once.
pub(super) const GRACE: Duration = Duration::from_secs(5);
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

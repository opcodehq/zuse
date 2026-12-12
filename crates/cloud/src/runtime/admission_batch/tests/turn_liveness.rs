//! Turn liveness deadline against real sealed admission, runtime lease and
//! authenticated progress (production audit 2026-12-02: turns stayed
//! "running" for 4.9 h and 17.8 h and held their queues).
//!
//! - an older computer (no liveness capability) is never judged;
//! - heartbeats (same-state progress with the next revision, as during a long
//!   tool call) keep a turn alive however long it runs;
//! - silence past the window fails the turn as `stalled`, apps read the class,
//!   and the conversation's queued message is delivered;
//! - a late report cannot reopen the stalled turn.

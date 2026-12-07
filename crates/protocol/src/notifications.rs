//! Shared notification baseline; completion is an explicit durable turn marker.
/// Which notification chime to play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationSound {
    /// An agent turn completed successfully.
    Done,
    /// The agent is waiting on a question (→ AwaitingInput).
    Request,
    /// A run failed or the durable connection state degraded.
    Attention,
}

use crate::{
    Session,
    view::{Indicator, effective_indicator},
};

/// Notification baseline is separate from the visual activity indicator:
/// going idle can mean cancellation, expiry, or an internal handoff.
#[derive(Debug, Clone)]
pub struct SessionNotificationState {
    indicator: Indicator,
    host: Option<String>,
    last_completed_turn: Option<String>,
    fresh: bool,
    last_completed_turn_automatic: bool,
    /// When the marker's turn completed (host clock), if the engine says.
    completed_at: Option<chrono::DateTime<chrono::Utc>>,
    /// When the session last entered a question or failure (host clock), if
    /// the engine says. Heartbeats never move it.
    urgent_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Upper bound for when every field of this row was last set.
    updated_at: chrono::DateTime<chrono::Utc>,
}

impl SessionNotificationState {
    pub fn new(session: &Session, now: chrono::DateTime<chrono::Utc>) -> Self {
        Self {
            last_completed_turn_automatic: session.last_completed_turn_automatic,
            completed_at: session.last_completed_turn_at,
            urgent_at: session.last_urgent_at,
            updated_at: session.updated_at,
            indicator: effective_indicator(Some(session), now),
            host: Some(session.device_id.clone()),
            last_completed_turn: session.last_completed_turn.clone(),
            fresh: now
                .signed_duration_since(session.updated_at)
                .num_milliseconds()
                <= crate::view::SESSION_STALE_MS,
        }
    }

    /// Call after saving the new baseline, including when delivery is pending
    /// or outputs are disabled. Suppressed pings must never be replayed later.
    pub fn sound_since(&self, prev: &Self, send_pending: bool) -> Option<NotificationSound> {
        let urgent = self.urgent_at.is_none() || self.new_urgent_since(prev);
        if urgent
            && self.indicator == Indicator::Errored
            && (prev.indicator != Indicator::Errored || self.new_urgent_since(prev))
        {
            return Some(NotificationSound::Attention);
        }
        if urgent
            && self.indicator == Indicator::AwaitingInput
            && (prev.indicator != Indicator::AwaitingInput || self.new_urgent_since(prev))
        {
            return Some(NotificationSound::Request);
        }
        if !self.last_completed_turn_automatic
            && !send_pending
            && self.fresh
            && self.last_completed_turn.is_some()
            && self.last_completed_turn != prev.last_completed_turn
        {
            return Some(NotificationSound::Done);
        }
        None
    }

    fn new_urgent_since(&self, prev: &Self) -> bool {
        self.host == prev.host
            && self.urgent_at.is_some_and(|at| {
                prev.urgent_at
                    .is_none_or(|old| at.timestamp_millis() > old.timestamp_millis())
            })
    }

    /// Whether the event behind `sound` provably happened before `barrier`:
    /// a completion by its turn's timestamp, a question or failure by the
    /// session's urgent-event timestamp, otherwise (older engines) by the
    /// row's `updated_at` (an upper bound for every transition it carries; a
    /// heartbeat can only move it later, which errs toward cueing).
    fn happened_before(
        &self,
        sound: NotificationSound,
        barrier: chrono::DateTime<chrono::Utc>,
    ) -> bool {
        let at = match sound {
            NotificationSound::Done => self.completed_at,
            NotificationSound::Request | NotificationSound::Attention => self.urgent_at,
        }
        .unwrap_or(self.updated_at);
        at < barrier
    }
}

/// What the human-alert gate said about a conversation when it was observed:
/// whether it may alert, and a fingerprint of every attention input consulted
/// (see [`crate::AttentionView::alert_gate`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AlertGate {
    pub allowed: bool,
    /// Policies plus their time-derived quiet state.
    pub generation: u64,
    /// Policy identities and membership only (no clock).
    pub policies: u64,
    /// Viewer-clock cutoff at which the conversation last stopped being quiet
    /// (a snooze expiring or an urgent event waking it). Seeds the baseline so
    /// nothing quiet replays, while the waking event can still cue. Not part
    /// of same_inputs.
    pub since: Option<chrono::DateTime<chrono::Utc>>,
}

impl AlertGate {
    /// Same decision from the same attention inputs. `since` is left out: an
    /// urgent event after a wake moves it while the gate stays open, and
    /// that must not reseed the baseline (dropping the event's cue).
    pub fn same_inputs(&self, other: &Self) -> bool {
        self.allowed == other.allowed
            && self.generation == other.generation
            && self.policies == other.policies
    }

    /// A gate with no attention inputs (older engines, side surfaces).
    pub fn plain(allowed: bool) -> Self {
        Self {
            allowed,
            generation: 0,
            policies: 0,
            since: None,
        }
    }
}

/// Per-conversation notification baselines shared by every client surface.
///
/// The baseline always advances, whether or not a cue may play. A first
/// sighting, any suppressed observation, and any change of the gate (Reopen,
/// a snooze expiring, a captain settling, attention
/// state first arriving) seed silently *before* comparing, so nothing that
/// happened while quiet replays when attention returns. A change observed
/// after that seed is new and cues normally.
///
/// When a conversation reopens (same policies, gate flips from quiet to
/// allowed), the baseline seeds at the gate's viewer-clock cutoff
/// ([`AlertGate::since`]) so the waking event itself still cues while anything
/// that completed while quiet does not. Clock skew between the viewer and a
/// session host can shift events near that cutoff.
#[derive(Debug, Clone, Default)]
pub struct NotificationBaselines {
    entries: std::collections::HashMap<String, Baseline>,
}

#[derive(Debug, Clone)]
struct Baseline {
    state: SessionNotificationState,
    gate: AlertGate,
    barrier: chrono::DateTime<chrono::Utc>,
}

impl NotificationBaselines {
    pub fn observe(
        &mut self,
        chat_id: &str,
        next: SessionNotificationState,
        gate: AlertGate,
        send_pending: bool,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Option<NotificationSound> {
        let barrier_floor = self.entries.get(chat_id).map(|e| e.barrier);
        let seeded = Baseline {
            state: next.clone(),
            gate,
            // A quiet observation keeps the existing floor rather than advancing
            // to `now`: otherwise a Working heartbeat seen just after a wake
            // event (but before the policy reflects it) would push the barrier
            // past the wake cutoff and suppress the waking cue on reopen.
            barrier: match barrier_floor {
                Some(floor) if gate.allowed => now.max(floor),
                Some(floor) => floor,
                None => now,
            },
        };
        let prev = self.entries.insert(chat_id.to_owned(), seeded)?;
        if !gate.allowed || next.host != prev.state.host {
            return None;
        }
        let same = prev.gate.same_inputs(&gate);
        let unchanged = prev.gate.policies == gate.policies;
        // When a conversation just stopped being quiet (same policies, gate
        // reopened), seed the baseline at the moment it reopened so nothing
        // that completed while quiet replays; the waking event is after the
        // cutoff and still cues. Any other gate change seeds silently at `now`.
        let barrier = if same {
            Some(prev.barrier)
        } else if !prev.gate.allowed && unchanged {
            gate.since
                .filter(|since| *since >= prev.barrier && *since <= now)
        } else {
            None
        };
        if let Some(entry) = self.entries.get_mut(chat_id)
            && let Some(barrier) = barrier
        {
            entry.barrier = barrier;
        }
        let sound = next.sound_since(&prev.state, send_pending)?;
        barrier
            .filter(|barrier| !next.happened_before(sound, *barrier))
            .map(|_| sound)
    }

    /// Forget conversations that no longer have a session row.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.entries.retain(|chat, _| keep(chat));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

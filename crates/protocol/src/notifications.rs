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

#[cfg(test)]
mod tests {
    use super::*;
    use NotificationSound as Sound;
    fn baseline(indicator: Indicator, turn: Option<&str>) -> SessionNotificationState {
        SessionNotificationState {
            indicator,
            host: None,
            last_completed_turn: turn.map(str::to_owned),
            fresh: true,
            last_completed_turn_automatic: false,
            completed_at: None,
            urgent_at: None,
            updated_at: chrono::DateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn automatic_coordinator_turns_never_chime_on_completion_but_failures_and_questions_do() {
        let automatic = |indicator, turn: Option<&str>| SessionNotificationState {
            last_completed_turn_automatic: true,
            ..baseline(indicator, turn)
        };
        let working = automatic(Indicator::Working, Some("human"));
        assert_eq!(
            automatic(Indicator::None, Some("wake")).sound_since(&working, false),
            None
        );
        assert_eq!(
            automatic(Indicator::AwaitingInput, Some("human")).sound_since(&working, false),
            Some(Sound::Request)
        );
        assert_eq!(
            automatic(Indicator::Errored, Some("human")).sound_since(&working, false),
            Some(Sound::Attention)
        );
        // The owner's next typed turn completes audibly again.
        assert_eq!(
            baseline(Indicator::None, Some("typed")).sound_since(&working, false),
            Some(Sound::Done)
        );
    }

    #[test]
    fn interrupted_and_expired_activity_never_chime() {
        let working = baseline(Indicator::Working, Some("old"));
        let idle = baseline(Indicator::None, Some("old"));
        assert_eq!(idle.sound_since(&working, false), None);
        // An older host without explicit completion metadata is silent too.
        assert_eq!(
            baseline(Indicator::None, None).sound_since(&baseline(Indicator::Working, None), false),
            None
        );
    }

    #[test]
    fn a_run_error_chimes_once_and_never_masquerades_as_completion() {
        let working = baseline(Indicator::Working, Some("old"));
        let errored = baseline(Indicator::Errored, Some("failed"));
        assert_eq!(errored.sound_since(&working, false), Some(Sound::Attention));
        assert_eq!(errored.sound_since(&errored, false), None);
    }

    #[test]
    fn ordinary_queue_completions_survive_coalesced_working_states() {
        let first = baseline(Indicator::Working, None);
        let second = baseline(Indicator::Working, Some("first"));
        assert_eq!(second.sound_since(&first, false), Some(Sound::Done));
        assert_eq!(second.sound_since(&second, false), None);
        let last = baseline(Indicator::None, Some("second"));
        assert_eq!(last.sound_since(&second, false), Some(Sound::Done));
        assert_eq!(last.sound_since(&last, false), None);
    }

    #[test]
    fn pending_send_consumes_completion_but_preserves_input_requests() {
        let before = baseline(Indicator::Working, None);
        let settled = baseline(Indicator::None, Some("first"));
        assert_eq!(settled.sound_since(&before, true), None);
        assert_eq!(settled.sound_since(&settled, false), None);
        let question = baseline(Indicator::AwaitingInput, Some("first"));
        assert_eq!(question.sound_since(&settled, true), Some(Sound::Request));
        assert_eq!(question.sound_since(&question, false), None);
    }

    #[test]
    fn stale_completion_is_consumed_without_replaying_on_a_heartbeat() {
        let before = baseline(Indicator::Working, None);
        let mut stale = baseline(Indicator::None, Some("old"));
        stale.fresh = false;
        assert_eq!(stale.sound_since(&before, false), None);
        let refreshed = baseline(Indicator::Working, Some("old"));
        assert_eq!(refreshed.sound_since(&stale, false), None);
    }

    fn at(secs: i64) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::from_timestamp(secs, 0).unwrap()
    }

    /// A row as the engine writes it: `updated` is the frame's time,
    /// `completed` the marker's completion time.
    fn row(
        indicator: Indicator,
        turn: Option<&str>,
        completed: Option<i64>,
        updated: i64,
    ) -> SessionNotificationState {
        SessionNotificationState {
            completed_at: completed.map(at),
            updated_at: at(updated),
            ..baseline(indicator, turn)
        }
    }

    #[test]
    fn suppressed_and_gate_changes_seed_silently_and_later_events_cue() {
        use Indicator::{AwaitingInput, Errored, Working};
        let allowed = AlertGate::plain(true);
        let quiet = AlertGate {
            allowed: false,
            generation: 7,
            policies: 7,
            since: None,
        };
        let reopened = AlertGate {
            allowed: true,
            generation: 8,
            policies: 8,
            since: None,
        };
        let mut b = NotificationBaselines::default();
        // First sighting seeds.
        let see = |b: &mut NotificationBaselines, r, g, now| b.observe("c", r, g, false, at(now));
        assert_eq!(see(&mut b, row(Working, None, None, 0), allowed, 0), None);
        // Settled: a completion and a question while quiet never cue...
        assert_eq!(
            see(
                &mut b,
                row(Indicator::None, Some("t1"), Some(10), 10),
                quiet,
                10
            ),
            None
        );
        assert_eq!(
            see(
                &mut b,
                row(AwaitingInput, Some("t1"), Some(10), 20),
                quiet,
                20
            ),
            None
        );
        // ...and Reopen coinciding with a completion frame seeds instead of
        // replaying the backlog.
        assert_eq!(
            see(
                &mut b,
                row(Indicator::None, Some("t2"), Some(25), 25),
                reopened,
                30
            ),
            None
        );
        // A turn that completes after the reopen is new and cues.
        assert_eq!(
            see(&mut b, row(Working, Some("t2"), Some(25), 40), reopened, 40),
            None
        );
        assert_eq!(
            see(
                &mut b,
                row(Indicator::None, Some("t3"), Some(50), 50),
                reopened,
                50
            ),
            Some(Sound::Done)
        );
        // Settle and Reopen landing between two observations still reseed: the
        // generation moved even though both observations were allowed.
        let again = AlertGate {
            allowed: true,
            generation: 9,
            policies: 9,
            since: None,
        };
        assert_eq!(
            see(&mut b, row(Errored, Some("t3"), Some(50), 60), again, 60),
            None
        );
        b.retain(|chat| chat != "c");
        assert_eq!(
            see(
                &mut b,
                row(Indicator::None, Some("t4"), Some(70), 70),
                again,
                70
            ),
            None,
            "a forgotten row seeds again"
        );
    }

    #[test]
    fn a_quiet_completion_delivered_after_the_reopen_frame_stays_silent() {
        use Indicator::{AwaitingInput, Working};
        let quiet = AlertGate {
            allowed: false,
            generation: 1,
            policies: 1,
            since: None,
        };
        let reopened = AlertGate {
            allowed: true,
            generation: 2,
            policies: 2,
            since: None,
        };
        let mut b = NotificationBaselines::default();
        let see =
            |b: &mut NotificationBaselines, chat, r, g, now| b.observe(chat, r, g, false, at(now));
        see(&mut b, "c", row(Working, Some("t0"), Some(0), 0), quiet, 0);
        // Reopen (or expiry) is observed first, with the cached Working row.
        assert_eq!(
            see(
                &mut b,
                "c",
                row(Working, Some("t0"), Some(0), 90),
                reopened,
                100
            ),
            None
        );
        // The completion that happened at 95, while quiet, arrives late in a
        // frame whose `updatedAt` a newer heartbeat already moved past the
        // reopen. Its completion time decides: silent.
        assert_eq!(
            see(
                &mut b,
                "c",
                row(Working, Some("t1"), Some(95), 105),
                reopened,
                106
            ),
            None
        );
        // A question raised before the reopen and delivered late is provably
        // old by its row time.
        assert_eq!(
            see(
                &mut b,
                "c",
                row(AwaitingInput, Some("t1"), Some(95), 99),
                reopened,
                107
            ),
            None
        );
        // A genuine human completion after the reopen still cues.
        assert_eq!(
            see(
                &mut b,
                "c",
                row(Indicator::None, Some("t2"), Some(110), 110),
                reopened,
                111
            ),
            Some(Sound::Done)
        );
        // Older hosts without completion times fall back to the row time,
        // which can only prove events old.
        see(&mut b, "d", row(Working, None, None, 0), quiet, 0);
        assert_eq!(
            see(&mut b, "d", row(Working, None, None, 100), reopened, 100),
            None
        );
        assert_eq!(
            see(
                &mut b,
                "d",
                row(Indicator::None, Some("x"), None, 98),
                reopened,
                101
            ),
            None
        );
        assert_eq!(
            see(
                &mut b,
                "d",
                row(Indicator::None, Some("y"), None, 102),
                reopened,
                103
            ),
            Some(Sound::Done)
        );
    }

    #[test]
    fn an_unobserved_expiry_keeps_quiet_events_silent_and_later_ones_audible() {
        let quiet = AlertGate {
            allowed: false,
            generation: 1,
            policies: 1,
            since: None,
        };
        let expired = AlertGate {
            allowed: true,
            generation: 2,
            policies: 1,
            since: Some(at(100)),
        };
        let mut b = NotificationBaselines::default();
        b.observe(
            "c",
            row(Indicator::Working, None, None, 50),
            quiet,
            false,
            at(50),
        );
        // The first frame after the deadline carries a completion from after
        // it: it cues, though nothing was observed at 100.
        assert_eq!(
            b.observe(
                "c",
                row(Indicator::None, Some("t"), Some(104), 104),
                expired,
                false,
                at(105)
            ),
            Some(Sound::Done)
        );
        let mut b = NotificationBaselines::default();
        b.observe(
            "c",
            row(Indicator::Working, None, None, 50),
            quiet,
            false,
            at(50),
        );
        // A completion from before the deadline, delivered after it, does not.
        assert_eq!(
            b.observe(
                "c",
                row(Indicator::None, Some("t"), Some(99), 103),
                expired,
                false,
                at(105)
            ),
            None
        );
    }

    /// A question or failure is dated by the session's urgent-event time, not
    /// by a heartbeat that later refreshed its row.
    #[test]
    fn urgent_cues_after_reopen_use_the_urgent_event_time() {
        use Indicator::{AwaitingInput, Errored, Working};
        let quiet = AlertGate {
            allowed: false,
            generation: 1,
            policies: 1,
            since: None,
        };
        let reopened = AlertGate {
            allowed: true,
            generation: 2,
            policies: 2,
            since: None,
        };
        let urgent = |indicator, urgent: Option<i64>, updated| SessionNotificationState {
            urgent_at: urgent.map(at),
            ..row(indicator, None, None, updated)
        };
        let reopen = |b: &mut NotificationBaselines| {
            b.observe("c", urgent(Working, None, 50), quiet, false, at(50));
            // Reopen observed at 100.
            b.observe("c", urgent(Working, None, 90), reopened, false, at(100));
        };
        // Asked at 95 while quiet; first delivered with a heartbeat time of 105.
        let mut b = NotificationBaselines::default();
        reopen(&mut b);
        assert_eq!(
            b.observe(
                "c",
                urgent(AwaitingInput, Some(95), 105),
                reopened,
                false,
                at(106)
            ),
            None
        );
        // Asked at 102, after the Reopen: it cues.
        let mut b = NotificationBaselines::default();
        reopen(&mut b);
        assert_eq!(
            b.observe(
                "c",
                urgent(AwaitingInput, Some(102), 105),
                reopened,
                false,
                at(106)
            ),
            Some(Sound::Request)
        );
        // A failure is dated the same way.
        let mut b = NotificationBaselines::default();
        reopen(&mut b);
        assert_eq!(
            b.observe(
                "c",
                urgent(Errored, Some(97), 108),
                reopened,
                false,
                at(109)
            ),
            None
        );
        // Older engines without the marker fall back to the row time.
        let mut b = NotificationBaselines::default();
        reopen(&mut b);
        assert_eq!(
            b.observe(
                "c",
                urgent(AwaitingInput, None, 105),
                reopened,
                false,
                at(106)
            ),
            Some(Sound::Request)
        );
        let mut b = NotificationBaselines::default();
        reopen(&mut b);
        assert_eq!(
            b.observe(
                "c",
                urgent(AwaitingInput, None, 99),
                reopened,
                false,
                at(106)
            ),
            None
        );
    }

    /// A repeated quiet heartbeat must not push the barrier past a later wake
    /// cutoff and swallow the question that reopens the chat.
    #[test]
    fn quiet_heartbeats_do_not_block_a_later_wake_cue() {
        let quiet = AlertGate {
            allowed: false,
            generation: 1,
            policies: 5,
            since: None,
        };
        let reopened = AlertGate {
            allowed: true,
            generation: 2,
            policies: 5,
            since: Some(at(99)),
        };
        let urgent = |indicator, urgent: Option<i64>, updated| SessionNotificationState {
            urgent_at: urgent.map(at),
            ..row(indicator, None, None, updated)
        };
        let mut b = NotificationBaselines::default();
        assert_eq!(
            b.observe(
                "c",
                urgent(Indicator::Working, None, 50),
                quiet,
                false,
                at(50)
            ),
            None
        );
        // A later quiet heartbeat: the barrier stays at the first quiet frame.
        assert_eq!(
            b.observe(
                "c",
                urgent(Indicator::Working, None, 101),
                quiet,
                false,
                at(101)
            ),
            None
        );
        // The question dated 100 reopens the chat: its cutoff (99) is below the
        // heartbeat time but still above the preserved barrier, so it cues.
        assert_eq!(
            b.observe(
                "c",
                urgent(Indicator::AwaitingInput, Some(100), 105),
                reopened,
                false,
                at(102)
            ),
            Some(Sound::Request)
        );
    }
}

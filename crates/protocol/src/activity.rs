//! The optional Activity sidebar: one unified list instead of the Standard
//! project/device tree. Regular threads sort into shelves; Zappers retain
//! their existing section and presentation.
//!
//! | Shelf   | Holds |
//! |---------|-------|
//! | Pinned  | pinned, not explicitly quiet |
//! | Active  | everything else not quiet and not running; recent returns lead |
//! | Working | unpinned and running (its own turn, child work it waits on) |
//! | Snoozed | an explicit snooze still in force |
//! | Settled | explicitly settled |
//!
//! Working is automatic and separate from Snooze: nothing is written when a
//! thread moves between Active and Working. A question, approval or failure
//! returns a thread to Active at once; an ordinary completion keeps it in
//! Working for a short grace ([`EXIT_GRACE`]) so a continuation that starts
//! right after doesn't bounce it. When a thread leaves Working it is stamped
//! with when it returned, so it leads Active until something newer happens.
//!
//! [`ActivityTracker`] is local, in-memory client state (per account and
//! organization scope); clients reset it when the scope changes. Mirrored
//! 1:1 in `apps/web-solid/src/core/activity-model.ts`.

use std::collections::HashMap;

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

use crate::attention::AttentionState;

/// How long an ordinary completion keeps a thread in Working.
pub const EXIT_GRACE: TimeDelta = TimeDelta::seconds(2);

/// Which sidebar the user chose. Device-local; Standard is the default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SidebarLayout {
    /// Projects (or devices, or a flat list) with pins and custom sections.
    #[default]
    Standard,
    /// One unified list: Pinned, Active, Working, Snoozed, Settled.
    Activity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ActivityShelf {
    Pinned,
    Active,
    Working,
    Snoozed,
    Settled,
}

impl ActivityShelf {
    pub const ALL: [Self; 5] = [
        Self::Pinned,
        Self::Active,
        Self::Working,
        Self::Snoozed,
        Self::Settled,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pinned => "Pinned",
            Self::Active => "Active",
            Self::Working => "Working",
            Self::Snoozed => "Snoozed",
            Self::Settled => "Settled",
        }
    }

    /// The lower shelves: collapsible, compact rows.
    pub fn quiet(self) -> bool {
        matches!(self, Self::Working | Self::Snoozed | Self::Settled)
    }

    /// Stable key for persisted collapse state.
    pub fn key(self) -> &'static str {
        match self {
            Self::Pinned => "pinned",
            Self::Active => "active",
            Self::Working => "working",
            Self::Snoozed => "snoozed",
            Self::Settled => "settled",
        }
    }

    /// What an empty shelf says.
    pub fn empty_text(self) -> &'static str {
        match self {
            Self::Pinned => "Nothing pinned",
            Self::Active => "Nothing needs you right now",
            Self::Working => "Nothing running",
            Self::Snoozed => "Nothing snoozed",
            Self::Settled => "Nothing settled",
        }
    }
}

/// The shelf for one entry. `attention` is the entry's own effective state
/// (a snooze woken by a newer question is Active); explicit Snooze and
/// Settle win over a pin, a pin wins over automatic Working.
pub fn shelf(attention: AttentionState, pinned: bool, working: bool) -> ActivityShelf {
    match attention {
        AttentionState::Settled => ActivityShelf::Settled,
        AttentionState::Snoozed { .. } => ActivityShelf::Snoozed,
        AttentionState::Active if pinned => ActivityShelf::Pinned,
        AttentionState::Active if working => ActivityShelf::Working,
        AttentionState::Active => ActivityShelf::Active,
    }
}

/// What a client observed about one entry right now.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Signal {
    /// Its own turn or work it waits on (child threads, workers, running
    /// subagents or background tasks on a live session row) is running.
    pub running: bool,
    /// It waits on the user (question, approval, plan, a captain's owner
    /// request) or failed.
    pub urgent: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Track {
    /// Seen running at the last observation.
    running: bool,
    /// An ordinary completion was first observed; it leaves Working at this
    /// deadline unless work resumes first. Stable across repeated reads.
    exit_at: Option<DateTime<Utc>>,
    /// When it last left Working.
    returned_at: Option<DateTime<Utc>>,
}

/// The tracker's verdict for one entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observation {
    /// In Working now (running, or inside the exit grace).
    pub working: bool,
    /// When it last returned from Working, for ordering Active.
    pub returned_at: Option<DateTime<Utc>>,
}

/// Local Working/return state. Survives selection, read state and view
/// remounts (clients hold one per scope); never persisted or synced.
#[derive(Debug, Clone, Default)]
pub struct ActivityTracker {
    tracks: HashMap<String, Track>,
}

impl ActivityTracker {
    /// Record `signal` for `id` at `now` and say where it belongs.
    ///
    /// The exit grace starts at the first observation that sees an ordinary
    /// (non-urgent) stop, however long ago work was last seen, so irregular
    /// observation never shortens it; resumed work cancels it and an urgent
    /// event bypasses it.
    pub fn observe(&mut self, id: &str, signal: Signal, now: DateTime<Utc>) -> Observation {
        let track = self.tracks.entry(id.to_owned()).or_default();
        let in_working = track.running || track.exit_at.is_some();
        if signal.urgent {
            if in_working {
                track.returned_at = Some(now);
            }
            track.running = false;
            track.exit_at = None;
        } else if signal.running {
            track.running = true;
            track.exit_at = None;
        } else if track.running {
            track.running = false;
            track.exit_at = Some(now + EXIT_GRACE);
        } else if let Some(exit_at) = track.exit_at
            && now >= exit_at
        {
            track.returned_at = Some(exit_at);
            track.exit_at = None;
        }
        Observation {
            working: track.running || track.exit_at.is_some(),
            returned_at: track.returned_at,
        }
    }

    /// The earliest pending exit deadline: the one time a client must look
    /// again without new data. Running entries never schedule anything.
    pub fn next_wake(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.tracks
            .values()
            .filter_map(|t| t.exit_at)
            .filter(|at| *at > now)
            .min()
    }

    /// Forget entries no longer listed.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.tracks.retain(|id, _| keep(id));
    }

    /// Account or organization changed: nothing carries across.
    pub fn reset(&mut self) {
        self.tracks.clear();
    }
}

/// What an Activity entry (a thread root or a captain's current coordinator
/// conversation) is doing. Shared by every client so they agree:
///
/// - running: a tab, a child conversation hanging off it, or (for a captain)
///   a worker is Working, or holds live background work (subagents, shells,
///   monitors). Session rows are staleness-checked, so a dead engine never
///   keeps anything in Working.
/// - urgent: a tab waits on the user or failed unseen; for a captain also an
///   open decision, an issue that needs the owner, or a worker's permission
///   prompt (only the owner can answer it). This is the Activity list's own
///   roll-up: Zapper views, moods and alerts are unaffected.
pub fn activity_signal(
    root: &str,
    chats: &[crate::Chat],
    sessions: &[crate::Session],
    zappers: &[crate::zappers::Zapper],
    now: DateTime<Utc>,
) -> Signal {
    activity_signal_on_hosts(root, chats, sessions, zappers, now, |_| true)
}

/// Activity signal with host presence supplied by the client. Offline hosts cannot hold Working.
pub fn activity_signal_on_hosts(
    root: &str,
    chats: &[crate::Chat],
    sessions: &[crate::Session],
    zappers: &[crate::zappers::Zapper],
    now: DateTime<Utc>,
    online: impl Fn(&str) -> bool,
) -> Signal {
    activity_signals_on_hosts(chats, sessions, zappers, now, online)
        .get(root)
        .copied()
        .unwrap_or_default()
}

/// Classify a snapshot using indexed roots, sessions, ancestors and worker ownership.
/// Ancestry is bounded and cycle-safe even for incomplete replicated catalogs.
pub fn activity_signals_on_hosts(
    chats: &[crate::Chat],
    sessions: &[crate::Session],
    zappers: &[crate::zappers::Zapper],
    now: DateTime<Utc>,
    online: impl Fn(&str) -> bool,
) -> std::collections::HashMap<String, Signal> {
    use crate::view::{Indicator, background_work, effective_indicator};
    use std::collections::{HashMap, HashSet};
    let by_id: HashMap<&str, &crate::Chat> = chats.iter().map(|c| (c.id.as_str(), c)).collect();
    let sessions: HashMap<&str, &crate::Session> =
        sessions.iter().map(|s| (s.chat_id.as_str(), s)).collect();
    let roots: HashMap<&str, &str> = chats
        .iter()
        .map(|chat| {
            let mut current = chat.id.as_str();
            let mut seen = HashSet::new();
            for _ in 0..128 {
                if !seen.insert(current) {
                    return (chat.id.as_str(), chat.id.as_str());
                }
                match by_id.get(current).and_then(|c| c.thread_id.as_deref()) {
                    Some(next) if next != current => current = next,
                    _ => return (chat.id.as_str(), current),
                }
            }
            (chat.id.as_str(), chat.id.as_str())
        })
        .collect();
    let mut owners: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut signals: HashMap<String, Signal> = HashMap::new();
    let captains: HashSet<&str> = zappers
        .iter()
        .map(|z| z.coordinator_chat_id.as_str())
        .collect();
    for z in zappers {
        for member in std::iter::once(z.coordinator_chat_id.as_str())
            .chain(z.workers.iter().map(|w| w.chat_id.as_str()))
        {
            owners
                .entry(member)
                .or_default()
                .insert(&z.coordinator_chat_id);
        }
        if z.decisions.iter().any(|d| d.answer.is_none())
            || z.issues
                .iter()
                .any(|i| i.details.status == crate::zappers::ZapperIssueStatus::NeedsYou)
        {
            signals
                .entry(z.coordinator_chat_id.clone())
                .or_default()
                .urgent = true;
        }
    }
    for chat in chats.iter().filter(|c| !c.archived) {
        let own = roots[chat.id.as_str()];
        let mut targets = HashSet::from([own]);
        targets.extend(owners.get(own).into_iter().flatten().copied());
        let mut parent = chat.parent_chat_id.as_deref();
        let mut seen = HashSet::new();
        for _ in 0..16 {
            let Some(id) = parent else {
                break;
            };
            if !seen.insert(id) {
                break;
            }
            let root = roots.get(id).copied().unwrap_or(id);
            targets.insert(root);
            targets.extend(owners.get(root).into_iter().flatten().copied());
            parent = by_id.get(id).and_then(|c| c.parent_chat_id.as_deref());
        }
        let row = sessions.get(chat.id.as_str()).copied();
        let indicator = effective_indicator(row, now);
        let running = row.is_some_and(|s| online(&s.device_id))
            && (indicator == Indicator::Working || background_work(row, now) > 0);
        for target in targets {
            let signal = signals.entry(target.to_owned()).or_default();
            signal.running |= running;
            signal.urgent |= (indicator == Indicator::AwaitingInput
                && (target == own
                    || (captains.contains(target)
                        && chat.parent_chat_id.is_none()
                        && row.and_then(|s| s.awaiting_input)
                            == Some(crate::AwaitingInputKind::Permission))))
                || (indicator == Indicator::Errored && target == own && chat.unseen());
        }
    }
    signals
}

/// Ordering key for Active: the later of the last activity and the last
/// return from Working, newest first. A thread that just returned leads.
pub fn active_rank(activity_at: Option<DateTime<Utc>>, returned_at: Option<DateTime<Utc>>) -> i64 {
    activity_at
        .max(returned_at)
        .map_or(i64::MIN, |at| at.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(ms: i64) -> DateTime<Utc> {
        DateTime::from_timestamp_millis(1_800_000_000_000 + ms).unwrap()
    }
    const RUN: Signal = Signal {
        running: true,
        urgent: false,
    };
    const DONE: Signal = Signal {
        running: false,
        urgent: false,
    };
    const ASK: Signal = Signal {
        running: false,
        urgent: true,
    };

    #[test]
    fn explicit_quiet_beats_pins_and_pins_beat_working() {
        let snoozed = AttentionState::Snoozed { until: ts(10) };
        assert_eq!(
            shelf(AttentionState::Settled, true, true),
            ActivityShelf::Settled
        );
        assert_eq!(shelf(snoozed, true, true), ActivityShelf::Snoozed);
        assert_eq!(
            shelf(AttentionState::Active, true, true),
            ActivityShelf::Pinned
        );
        assert_eq!(
            shelf(AttentionState::Active, false, true),
            ActivityShelf::Working
        );
        assert_eq!(
            shelf(AttentionState::Active, false, false),
            ActivityShelf::Active
        );
        assert!(ActivityShelf::Working.quiet() && !ActivityShelf::Active.quiet());
    }

    #[test]
    fn exit_grace_starts_at_the_first_observed_stop_and_stays_stable() {
        let mut t = ActivityTracker::default();
        assert!(t.observe("a", RUN, ts(0)).working);
        // Running entries never schedule a wake.
        assert_eq!(t.next_wake(ts(0)), None);
        // Observed late: the grace still runs a full two seconds from here.
        assert!(t.observe("a", DONE, ts(10_000)).working);
        assert_eq!(t.next_wake(ts(10_000)), Some(ts(12_000)));
        // Repeated reads keep the same deadline.
        assert!(t.observe("a", DONE, ts(11_000)).working);
        assert!(t.observe("a", DONE, ts(11_999)).working);
        assert_eq!(t.next_wake(ts(11_999)), Some(ts(12_000)));
        let back = t.observe("a", DONE, ts(12_000));
        assert_eq!(
            back,
            Observation {
                working: false,
                returned_at: Some(ts(12_000))
            }
        );
        assert_eq!(t.next_wake(ts(12_000)), None);
        // The return survives later observations (selection, read state).
        assert_eq!(
            t.observe("a", DONE, ts(20_000)).returned_at,
            Some(ts(12_000))
        );
        assert!(active_rank(Some(ts(0)), back.returned_at) > active_rank(Some(ts(11_000)), None));
    }

    #[test]
    fn a_continuation_inside_the_grace_cancels_it() {
        let mut t = ActivityTracker::default();
        t.observe("a", RUN, ts(0));
        assert!(t.observe("a", DONE, ts(100)).working);
        assert!(t.observe("a", RUN, ts(1_000)).working);
        assert_eq!(t.next_wake(ts(1_000)), None);
        // The old deadline no longer applies; a new stop starts a new grace.
        assert!(t.observe("a", RUN, ts(2_500)).working);
        assert!(t.observe("a", DONE, ts(3_000)).working);
        assert!(t.observe("a", DONE, ts(4_999)).working);
        assert!(!t.observe("a", DONE, ts(5_000)).working);
    }

    #[test]
    fn questions_and_failures_return_immediately_and_are_never_working() {
        let mut t = ActivityTracker::default();
        t.observe("a", RUN, ts(0));
        let asked = t.observe("a", ASK, ts(100));
        assert!(!asked.working);
        assert_eq!(asked.returned_at, Some(ts(100)));
        // Urgency inside a grace returns at once, too.
        t.observe("a", RUN, ts(200));
        assert!(t.observe("a", DONE, ts(300)).working);
        assert_eq!(t.observe("a", ASK, ts(400)).returned_at, Some(ts(400)));
        assert_eq!(t.next_wake(ts(400)), None);
        // A running entry that also waits on the user stays out of Working.
        let both = Signal {
            running: true,
            urgent: true,
        };
        assert!(!t.observe("b", both, ts(0)).working);
        // Never seen running: no return stamp, ordinary activity order.
        assert_eq!(t.observe("c", ASK, ts(0)).returned_at, None);
    }

    #[test]
    fn scope_reset_and_retain_forget_state() {
        let mut t = ActivityTracker::default();
        t.observe("a", RUN, ts(0));
        t.observe("b", RUN, ts(0));
        t.retain(|id| id == "a");
        assert!(!t.observe("b", DONE, ts(10)).working);
        t.reset();
        assert!(!t.observe("a", DONE, ts(10)).working);
        assert_eq!(t.next_wake(ts(10)), None);
    }

    #[test]
    fn offline_hosts_cannot_hold_working_even_with_fresh_rows() {
        let now = ts(100_000);
        let chats = vec![crate::attention::tests::chat("root", None, None)];
        let sessions = vec![row(
            "root",
            "working",
            now,
            serde_json::json!({"runningSubagents": 1}),
        )];
        assert!(activity_signal("root", &chats, &sessions, &[], now).running);
        assert!(!activity_signal_on_hosts("root", &chats, &sessions, &[], now, |_| false).running);
    }

    fn row(
        chat: &str,
        status: &str,
        updated: DateTime<Utc>,
        extra: serde_json::Value,
    ) -> crate::Session {
        let mut value = serde_json::json!({
            "chatId": chat, "deviceId": "d", "status": status,
            "startedAt": null, "updatedAt": updated,
        });
        if let (Some(base), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
            base.extend(extra.clone());
        }
        serde_json::from_value(value).expect("session fixture")
    }

    #[test]
    fn signals_aggregate_tabs_children_and_workers_and_ignore_stale_rows() {
        use crate::attention::tests::{chat, zapper};
        let now = ts(100_000);
        let chats = vec![
            chat("root", None, None),
            chat("tab", Some("root"), None),
            chat("side", None, Some("tab")),
            chat("zapper-z-1", None, None),
            chat("zapper-worker-a", None, None),
        ];
        let zappers = vec![zapper("z", "zapper-z-1", &[], &["zapper-worker-a"])];
        let signal = |sessions: &[crate::Session], id: &str| {
            activity_signals_on_hosts(&chats, sessions, &zappers, now, |_| true)[id]
        };
        let live = now - TimeDelta::seconds(1);
        let stale = now - TimeDelta::seconds(60);
        // A sibling tab working runs the thread; a stale one doesn't.
        assert!(
            signal(
                &[row("tab", "working", live, serde_json::json!({}))],
                "root"
            )
            .running
        );
        assert!(
            !signal(
                &[row("tab", "working", stale, serde_json::json!({}))],
                "root"
            )
            .running
        );
        // A child conversation the thread waits on runs it; its question is its own.
        let child = signal(
            &[row("side", "awaitingInput", live, serde_json::json!({}))],
            "root",
        );
        assert!(!child.urgent);
        assert!(
            signal(
                &[row("side", "working", live, serde_json::json!({}))],
                "root"
            )
            .running
        );
        // A sibling's question returns the thread even while another tab runs.
        let both = signal(
            &[
                row("root", "working", live, serde_json::json!({})),
                row("tab", "awaitingInput", live, serde_json::json!({})),
            ],
            "root",
        );
        assert!(both.running && both.urgent);
        // Background work counts only on a live row.
        let held = serde_json::json!({"runningSubagents": 1});
        assert!(signal(&[row("root", "idle", live, held.clone())], "root").running);
        assert!(!signal(&[row("root", "idle", stale, held)], "root").running);
        // Captains: a working worker keeps them running; an ordinary worker
        // question doesn't reach the owner, a permission prompt does.
        assert!(
            signal(
                &[row(
                    "zapper-worker-a",
                    "working",
                    live,
                    serde_json::json!({})
                )],
                "zapper-z-1"
            )
            .running
        );
        let asks = |kind: &str| {
            signal(
                &[row(
                    "zapper-worker-a",
                    "awaitingInput",
                    live,
                    serde_json::json!({"awaitingInput": kind}),
                )],
                "zapper-z-1",
            )
            .urgent
        };
        assert!(!asks("question"));
        assert!(asks("permission"));
        // An open decision or an issue that needs the owner is urgent.
        let mut deciding = zappers.clone();
        deciding[0].decisions = serde_json::from_value(serde_json::json!([
            {"id": "q", "workerChatId": null, "question": "Ship?", "answer": null}
        ]))
        .unwrap();
        assert!(activity_signal("zapper-z-1", &chats, &[], &deciding, now).urgent);
    }

    #[test]
    fn batch_isolates_roots_and_bounds_cyclic_ancestry() {
        use crate::attention::tests::{chat, zapper};
        let now = ts(100_000);
        let chats = vec![
            chat("root", None, None),
            chat("tab", Some("root"), None),
            chat("child", None, Some("tab")),
            chat("other", None, None),
            chat("captain", None, None),
            chat("worker", None, None),
            chat("cycle-a", Some("cycle-b"), Some("cycle-b")),
            chat("cycle-b", Some("cycle-a"), Some("cycle-a")),
        ];
        let sessions = vec![
            row("tab", "awaitingInput", now, serde_json::json!({})),
            row(
                "child",
                "idle",
                now,
                serde_json::json!({"runningSubagents": 1}),
            ),
            row(
                "worker",
                "awaitingInput",
                now,
                serde_json::json!({"awaitingInput":"permission"}),
            ),
            row(
                "other",
                "working",
                now,
                serde_json::json!({"deviceId":"offline"}),
            ),
            row("cycle-a", "working", now, serde_json::json!({})),
        ];
        let zappers = vec![zapper("c", "captain", &[], &["worker"])];
        let signals =
            activity_signals_on_hosts(&chats, &sessions, &zappers, now, |id| id != "offline");
        assert_eq!(
            signals["root"],
            Signal {
                running: true,
                urgent: true
            }
        );
        assert_eq!(signals["captain"], ASK);
        assert_eq!(signals["other"], DONE);
        assert!(signals["cycle-b"].running);
        let ordinary = activity_signals_on_hosts(
            &chats,
            &[row(
                "worker",
                "awaitingInput",
                now,
                serde_json::json!({"awaitingInput":"question"}),
            )],
            &zappers,
            now,
            |_| true,
        );
        assert_eq!(ordinary["captain"], DONE);
        assert!(ordinary["worker"].urgent);
    }

    #[test]
    fn layout_choice_defaults_to_standard() {
        assert_eq!(SidebarLayout::default(), SidebarLayout::Standard);
        assert_eq!(
            serde_json::to_string(&SidebarLayout::Activity).unwrap(),
            "\"activity\""
        );
    }
}

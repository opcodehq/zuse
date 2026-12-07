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
    /// Its own turn or work it waits on (child threads, running
    /// subagents or background tasks on a live session row) is running.
    pub running: bool,
    /// It waits on the user (question, approval or plan request) or failed.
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

/// What a regular thread root is doing. Live tabs and child conversations
/// contribute running work; questions and unseen failures are urgent only
/// for their own thread. Offline or stale rows cannot hold Working.
pub fn activity_signal(
    root: &str,
    chats: &[crate::Chat],
    sessions: &[crate::Session],
    now: DateTime<Utc>,
) -> Signal {
    activity_signal_on_hosts(root, chats, sessions, now, |_| true)
}

/// Activity signal with host presence supplied by the client. Offline hosts cannot hold Working.
pub fn activity_signal_on_hosts(
    root: &str,
    chats: &[crate::Chat],
    sessions: &[crate::Session],
    now: DateTime<Utc>,
    online: impl Fn(&str) -> bool,
) -> Signal {
    activity_signals_on_hosts(chats, sessions, now, online)
        .get(root)
        .copied()
        .unwrap_or_default()
}

/// Classify a snapshot using indexed roots, sessions and ancestors.
/// Ancestry is bounded and cycle-safe even for incomplete replicated catalogs.
pub fn activity_signals_on_hosts(
    chats: &[crate::Chat],
    sessions: &[crate::Session],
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
    let mut signals: HashMap<String, Signal> = HashMap::new();
    for chat in chats.iter().filter(|c| !c.archived) {
        let own = roots[chat.id.as_str()];
        let mut targets = HashSet::from([own]);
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
            parent = by_id.get(id).and_then(|c| c.parent_chat_id.as_deref());
        }
        let row = sessions.get(chat.id.as_str()).copied();
        let indicator = effective_indicator(row, now);
        let running = row.is_some_and(|s| online(&s.device_id))
            && (indicator == Indicator::Working || background_work(row, now) > 0);
        for target in targets {
            let signal = signals.entry(target.to_owned()).or_default();
            signal.running |= running;
            signal.urgent |= (indicator == Indicator::AwaitingInput && target == own)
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

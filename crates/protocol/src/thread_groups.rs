//! Thread groups for the Activity sidebar: user-named groups that keep related
//! threads together across projects and computers.
//!
//! Unlike Standard-layout [`crate::SidebarSection`]s (which are mutually
//! exclusive with Pinned), thread groups are orthogonal to Pinned / Active /
//! Working / Snoozed / Settled:
//! - A thread belongs to at most one group.
//! - A grouped thread stays with its group in Active or Pinned even while
//!   running (it does not jump into the Working shelf).
//! - Any pinned non-quiet member keeps the group's other non-quiet members
//!   with it in Pinned. Snoozed and Settled stay per thread.
//! - A group with members in multiple shelves gets a heading in each shelf.
//! - In Active, groups list above ungrouped threads.
//! - Groups in Snoozed and Settled start collapsed; Pinned and Active start
//!   expanded. Collapse state is device-local.

use serde::{Deserialize, Serialize};

use crate::activity::ActivityShelf;
use crate::entities::ChatIndicator;
use crate::sidebar_pins::section_insert_index;

pub const MAX_THREAD_GROUPS: usize = 200;
pub const MAX_THREAD_GROUP_NAME_CHARS: usize = 80;
pub const MAX_TOGGLED_THREAD_GROUPS: usize = 200;

/// Supported accent tint color keys for a thread group.
pub const THREAD_GROUP_COLORS: [&str; 10] = [
    "blue", "purple", "pink", "red", "orange", "amber", "green", "teal", "cyan", "gray",
];

/// A synced group of related threads (local chats or cloud workspaces).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGroup {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_ids: Vec<String>,
}

/// Group intents share the sidebar pin queue so edits apply in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum ThreadGroupChange {
    #[serde(rename_all = "camelCase")]
    Create {
        id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        session_ids: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    Update {
        id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
    },
    Dissolve {
        id: String,
    },
    /// Move a thread into a group (or out of every group when `group_id` is
    /// `None`). `after` and `before` place it among the group's members;
    /// omitting both appends at the end.
    #[serde(rename_all = "camelCase")]
    Assign {
        session_id: String,
        group_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
    },
}

/// Normalize a user-typed group name: replace control characters with spaces,
/// trim, and clamp to [`MAX_THREAD_GROUP_NAME_CHARS`]. Returns `None` if empty.
pub fn normalize_thread_group_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clamped: String = trimmed.chars().take(MAX_THREAD_GROUP_NAME_CHARS).collect();
    let final_name = clamped.trim().to_owned();
    (!final_name.is_empty()).then_some(final_name)
}

pub fn normalize_thread_group_icon(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 32)
        .map(str::to_owned)
}

pub fn normalize_thread_group_color(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| THREAD_GROUP_COLORS.contains(s))
        .map(str::to_owned)
}

pub fn valid_thread_group_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:@/-".contains(&b))
}

pub fn valid_thread_group_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:@/-".contains(&b))
}

impl ThreadGroupChange {
    pub fn project(&self, groups: &mut Vec<ThreadGroup>) {
        match self {
            Self::Create {
                id,
                name,
                icon,
                color,
                session_ids,
            } => {
                if groups.iter().any(|g| g.id == *id) {
                    return;
                }
                let Some(name) = normalize_thread_group_name(name) else {
                    return;
                };
                let mut unique = Vec::new();
                for sid in session_ids {
                    if !unique.contains(sid) {
                        unique.push(sid.clone());
                    }
                }
                for g in groups.iter_mut() {
                    g.session_ids.retain(|sid| !unique.contains(sid));
                }
                groups.push(ThreadGroup {
                    id: id.clone(),
                    name,
                    icon: normalize_thread_group_icon(icon.as_deref()),
                    color: normalize_thread_group_color(color.as_deref()),
                    session_ids: unique,
                });
            }
            Self::Update {
                id,
                name,
                icon,
                color,
            } => {
                if let Some(group) = groups.iter_mut().find(|g| g.id == *id) {
                    if let Some(name) = normalize_thread_group_name(name) {
                        group.name = name;
                    }
                    group.icon = normalize_thread_group_icon(icon.as_deref());
                    group.color = normalize_thread_group_color(color.as_deref());
                }
            }
            Self::Dissolve { id } => {
                groups.retain(|g| g.id != *id);
            }
            Self::Assign {
                session_id,
                group_id,
                after,
                before,
            } => {
                for g in groups.iter_mut() {
                    g.session_ids.retain(|id| id != session_id);
                }
                if let Some(target_id) = group_id
                    && let Some(group) = groups.iter_mut().find(|g| &g.id == target_id)
                {
                    let index = section_insert_index(&group.session_ids, after, before);
                    group.session_ids.insert(index, session_id.clone());
                }
            }
        }
    }
}

/// Snoozed and Settled hold threads set aside, so their groups start collapsed.
pub fn thread_group_starts_collapsed(shelf: ActivityShelf) -> bool {
    matches!(shelf, ActivityShelf::Snoozed | ActivityShelf::Settled)
}

/// Storage key for a group's collapse toggle. Pinned and Active share the bare
/// group ID so pinning/unpinning preserves expand/collapse state; Snoozed and
/// Settled use shelf-scoped keys so toggling there never affects Active/Pinned.
pub fn thread_group_collapse_key(shelf: ActivityShelf, group_id: &str) -> String {
    if thread_group_starts_collapsed(shelf) {
        format!("{}:{group_id}", shelf.key())
    } else {
        group_id.to_owned()
    }
}

pub fn thread_group_collapsed(shelf: ActivityShelf, group_id: &str, toggled: &[String]) -> bool {
    let key = thread_group_collapse_key(shelf, group_id);
    toggled.iter().any(|k| k == &key) != thread_group_starts_collapsed(shelf)
}

pub fn toggle_thread_group_collapse(
    toggled: &mut Vec<String>,
    shelf: ActivityShelf,
    group_id: &str,
) {
    let key = thread_group_collapse_key(shelf, group_id);
    if let Some(pos) = toggled.iter().position(|k| k == &key) {
        toggled.remove(pos);
    } else {
        toggled.push(key);
        if toggled.len() > MAX_TOGGLED_THREAD_GROUPS {
            let excess = toggled.len() - MAX_TOGGLED_THREAD_GROUPS;
            toggled.drain(0..excess);
        }
    }
}

/// Most urgent status among a collapsed group's members, or `None` when every
/// member is idle (so the collapsed header displays its member count instead).
pub fn collapsed_group_indicator(
    indicators: impl IntoIterator<Item = ChatIndicator>,
) -> Option<ChatIndicator> {
    fn rank(ind: ChatIndicator) -> u8 {
        match ind {
            ChatIndicator::AwaitingInput => 4,
            ChatIndicator::Working => 3,
            ChatIndicator::Errored => 2,
            ChatIndicator::Completed => 1,
            ChatIndicator::Idle => 0,
        }
    }
    indicators
        .into_iter()
        .filter(|&ind| ind != ChatIndicator::Idle)
        .max_by_key(|&ind| rank(ind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_name_trims_control_chars_and_clamps() {
        assert_eq!(normalize_thread_group_name("  \n\t "), None);
        assert_eq!(
            normalize_thread_group_name("  auth\nrefactor\t "),
            Some("auth refactor".into())
        );
        let long = "a".repeat(120);
        assert_eq!(
            normalize_thread_group_name(&long).unwrap().chars().count(),
            MAX_THREAD_GROUP_NAME_CHARS
        );
    }

    #[test]
    fn project_create_assign_update_dissolve() {
        let mut groups = Vec::new();
        ThreadGroupChange::Create {
            id: "g1".into(),
            name: "Launch".into(),
            icon: Some("rocket".into()),
            color: Some("blue".into()),
            session_ids: vec!["c1".into(), "c2".into()],
        }
        .project(&mut groups);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].session_ids, vec!["c1", "c2"]);

        ThreadGroupChange::Assign {
            session_id: "c3".into(),
            group_id: Some("g1".into()),
            after: None,
            before: Some("c2".into()),
        }
        .project(&mut groups);
        assert_eq!(groups[0].session_ids, vec!["c1", "c3", "c2"]);

        ThreadGroupChange::Update {
            id: "g1".into(),
            name: "v2 Launch".into(),
            icon: Some("sparkles".into()),
            color: Some("purple".into()),
        }
        .project(&mut groups);
        assert_eq!(groups[0].name, "v2 Launch");
        assert_eq!(groups[0].icon.as_deref(), Some("sparkles"));
        assert_eq!(groups[0].color.as_deref(), Some("purple"));

        ThreadGroupChange::Dissolve { id: "g1".into() }.project(&mut groups);
        assert!(groups.is_empty());
    }

    #[test]
    fn collapse_defaults_and_toggle() {
        let mut toggled = Vec::new();
        assert!(!thread_group_collapsed(
            ActivityShelf::Active,
            "g1",
            &toggled
        ));
        assert!(!thread_group_collapsed(
            ActivityShelf::Pinned,
            "g1",
            &toggled
        ));
        assert!(thread_group_collapsed(
            ActivityShelf::Snoozed,
            "g1",
            &toggled
        ));
        assert!(thread_group_collapsed(
            ActivityShelf::Settled,
            "g1",
            &toggled
        ));

        toggle_thread_group_collapse(&mut toggled, ActivityShelf::Active, "g1");
        assert!(thread_group_collapsed(
            ActivityShelf::Active,
            "g1",
            &toggled
        ));
        assert!(thread_group_collapsed(
            ActivityShelf::Pinned,
            "g1",
            &toggled
        ));
        assert!(thread_group_collapsed(
            ActivityShelf::Settled,
            "g1",
            &toggled
        ));

        toggle_thread_group_collapse(&mut toggled, ActivityShelf::Settled, "g1");
        assert!(!thread_group_collapsed(
            ActivityShelf::Settled,
            "g1",
            &toggled
        ));
        assert!(thread_group_collapsed(
            ActivityShelf::Active,
            "g1",
            &toggled
        ));
    }

    #[test]
    fn collapsed_indicator_picks_most_urgent() {
        assert_eq!(
            collapsed_group_indicator([ChatIndicator::Idle, ChatIndicator::Idle]),
            None
        );
        assert_eq!(
            collapsed_group_indicator([ChatIndicator::Completed, ChatIndicator::Working]),
            Some(ChatIndicator::Working)
        );
        assert_eq!(
            collapsed_group_indicator([ChatIndicator::Working, ChatIndicator::AwaitingInput]),
            Some(ChatIndicator::AwaitingInput)
        );
    }
}

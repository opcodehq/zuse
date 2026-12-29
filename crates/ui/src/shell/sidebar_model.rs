//! What the Standard sidebar lists, and in which order: pinned chats, the
//! user's sections, then device or project groups (or one list), each with
//! its local chats and cloud rows interleaved by time and long groups
//! previewed. Rendering, jump slots, session cycling, reveal and the
//! multi-computer sidebar all read this one model, so keyboard order never
//! drifts from the screen. No GPUI types: the shell gathers an [`Input`]
//! and [`Model::new`] does the rest.
use std::collections::{HashMap, HashSet};

use serde_json::Value;
use zuse_protocol::{ChatIndicator, SidebarSection};

use crate::settings::{SidebarOrganization, SidebarSort};

/// A cloud row's id where rows are named by one string (element ids, menus,
/// links): `cloud:<workspace>`, or `cloud:launch:<draft key>` for a new chat
/// still being created.
const CLOUD_PREFIX: &str = "cloud:";
const LAUNCH_PREFIX: &str = "launch:";

/// A row a click, jump or cycle opens.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RowId {
    /// A local chat on the computer whose sidebar lists it.
    Chat(String),
    /// A cloud chat, by workspace.
    Cloud(String),
    /// A new cloud chat still being created, by its draft key.
    Launch(String),
}

impl RowId {
    /// Read a row's string id.
    pub(crate) fn parse(id: &str) -> Self {
        match id.strip_prefix(CLOUD_PREFIX) {
            Some(rest) => match rest.strip_prefix(LAUNCH_PREFIX) {
                Some(key) => Self::Launch(key.to_owned()),
                None => Self::Cloud(rest.to_owned()),
            },
            None => Self::Chat(id.to_owned()),
        }
    }

    /// The row's string id; [`Self::parse`] reads it back.
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Chat(id) => id.clone(),
            Self::Cloud(workspace) => format!("{CLOUD_PREFIX}{workspace}"),
            Self::Launch(key) => format!("{CLOUD_PREFIX}{LAUNCH_PREFIX}{key}"),
        }
    }

    /// The string id of a cloud chat's row.
    pub(crate) fn cloud_key(workspace: &str) -> String {
        Self::Cloud(workspace.to_owned()).key()
    }

    pub(crate) fn chat(&self) -> Option<&str> {
        match self {
            Self::Chat(id) => Some(id),
            _ => None,
        }
    }

    pub(crate) fn workspace(&self) -> Option<&str> {
        match self {
            Self::Cloud(workspace) => Some(workspace),
            _ => None,
        }
    }

    /// A cloud chat, listed or still being created.
    pub(crate) fn is_cloud(&self) -> bool {
        !matches!(self, Self::Chat(_))
    }
}

impl From<&str> for RowId {
    fn from(id: &str) -> Self {
        Self::parse(id)
    }
}

impl PartialEq<str> for RowId {
    fn eq(&self, other: &str) -> bool {
        *self == Self::parse(other)
    }
}

impl PartialEq<&str> for RowId {
    fn eq(&self, other: &&str) -> bool {
        *self == Self::parse(other)
    }
}

impl PartialEq<String> for RowId {
    fn eq(&self, other: &String) -> bool {
        *self == Self::parse(other)
    }
}

/// One account cloud chat as the sidebar reads it, parsed once from the
/// account's list. `raw` is handed on to the conversation it opens.
#[derive(Clone, Debug)]
pub(crate) struct CloudRow {
    pub id: RowId,
    pub workspace: String,
    pub session: Option<String>,
    pub project: String,
    pub title: Option<String>,
    pub state: Option<String>,
    pub branch: Option<String>,
    pub created_at: i64,
    pub updated_at: Option<i64>,
    /// When its last message was sent or answered; servers before the field
    /// leave it out.
    pub last_message_at: Option<i64>,
    /// Its turn as the server's list has it: `running` or `waiting-input`.
    pub turn: Option<String>,
    pub raw: Value,
}

impl CloudRow {
    /// `None` for a row without a workspace.
    pub(crate) fn parse(raw: &Value) -> Option<Self> {
        let workspace = raw["workspaceId"].as_str()?.to_owned();
        let text = |key: &str| {
            raw[key]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let id = match raw["pendingLaunch"].as_str() {
            Some(key) => RowId::Launch(key.to_owned()),
            None => RowId::Cloud(workspace.clone()),
        };
        Some(Self {
            id,
            session: text("initialSessionId"),
            project: raw["projectId"].as_str().unwrap_or_default().to_owned(),
            title: raw["title"]
                .as_str()
                .filter(|title| !title.trim().is_empty())
                .map(str::to_owned),
            state: text("state"),
            branch: ["branch", "branchName", "headBranch"]
                .into_iter()
                .find_map(|key| raw[key].as_str().map(str::trim).map(str::to_owned)),
            created_at: raw["createdAt"].as_i64().unwrap_or_default(),
            updated_at: raw["updatedAt"].as_i64(),
            last_message_at: raw["lastMessageAt"].as_i64(),
            turn: text("turn"),
            workspace,
            raw: raw.clone(),
        })
    }

    pub(crate) fn launch(&self) -> Option<&str> {
        match &self.id {
            RowId::Launch(key) => Some(key),
            _ => None,
        }
    }

    pub(crate) fn attention(
        &self,
        entries: &[zuse_protocol::AttentionEntry],
        now: chrono::DateTime<chrono::Utc>,
    ) -> zuse_protocol::AttentionState {
        Self::viewer_attention(
            entries,
            &self.workspace,
            now,
            self.raw["lastTeammateMessageAt"].as_i64(),
        )
    }

    pub(crate) fn viewer_attention(
        entries: &[zuse_protocol::AttentionEntry],
        workspace: &str,
        now: chrono::DateTime<chrono::Utc>,
        last_teammate_message_at: Option<i64>,
    ) -> zuse_protocol::AttentionState {
        use zuse_protocol::{AttentionPolicy, AttentionState, AttentionTarget};
        let target = AttentionTarget::CloudWorkspace {
            workspace_id: workspace.into(),
        };
        let Some(policy) = zuse_protocol::attention::policy_for(entries, &target) else {
            return AttentionState::Active;
        };
        if let AttentionPolicy::Snoozed {
            since: Some(since), ..
        } = policy
            && last_teammate_message_at.is_some_and(|at| at > since.timestamp_millis())
        {
            return AttentionState::Active;
        }
        policy.state(now)
    }

    /// When it last changed, for its age.
    pub(crate) fn updated(&self) -> i64 {
        self.last_message_at
            .or(self.updated_at)
            .unwrap_or(self.created_at)
    }

    /// The time it sorts by, in epoch milliseconds.
    pub(crate) fn sort_time(&self, sort: SidebarSort) -> i64 {
        match sort {
            SidebarSort::Created => self.created_at,
            SidebarSort::LastUpdated => self.updated(),
        }
    }

    /// Its status. Starting and resuming read as activity, like a local
    /// run; an idle or sleeping computer shows its age, like any idle chat.
    /// An open conversation knows first that its agent is mid-turn or waits
    /// on the user; the turn the list says it has shows whether or not a
    /// conversation here follows the chat, and nothing hides it. With no
    /// turn, one that finished out of sight reads done until the chat is
    /// opened, and a computer seen online is idle even while the listed row
    /// still reads starting. A computer that was refused its start runs
    /// nothing, however long its row stays at starting.
    pub(crate) fn status(&self, activity: &crate::state::CloudChatActivity) -> ChatIndicator {
        let live = activity.live.unwrap_or_default();
        let settled = if activity.unseen {
            ChatIndicator::Completed
        } else {
            ChatIndicator::Idle
        };
        match self.state.as_deref() {
            _ if live.working => ChatIndicator::Working,
            _ if live.awaiting_input => ChatIndicator::AwaitingInput,
            _ if !live.online && crate::state::refused_start(&self.raw).is_some() => {
                ChatIndicator::Errored
            }
            _ if self.turn.as_deref() == Some("running") => ChatIndicator::Working,
            _ if self.turn.as_deref() == Some("waiting-input") => ChatIndicator::AwaitingInput,
            _ if live.online => settled,
            Some("ready" | "paused" | "pausing" | "archived") => settled,
            Some("failed" | "error" | "blocked") => ChatIndicator::Errored,
            _ => ChatIndicator::Working,
        }
    }
}

/// A row as the model takes it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub id: RowId,
    /// The time it sorts by, in epoch milliseconds.
    pub time: i64,
    pub status: ChatIndicator,
    /// Its device or project group as (key, label); `None` in one list.
    pub group: Option<(String, String)>,
}

/// Threads a project shows before "Show more".
pub(crate) const PROJECT_PREVIEW: usize = 4;
/// The single list's "Show more" key.
pub(crate) const ALL_THREADS_KEY: &str = "all";

/// Everything the Standard sidebar's order depends on.
pub(crate) struct Input<'a> {
    pub organization: SidebarOrganization,
    /// Local chats, in any order.
    pub chats: Vec<Entry>,
    /// Cloud rows that can open, grouped in catalog order.
    pub clouds: Vec<Entry>,
    /// The saved pin order.
    pub pins: &'a [String],
    /// The pin order a pinned row's drag froze when it began, while that
    /// drag lasts: the rows under the pointer hold still even if the saved
    /// pins change.
    pub frozen_pins: Option<&'a [String]>,
    pub pinned_open: bool,
    pub sections: &'a [SidebarSection],
    /// Collapse keys ([`collapse_key`]) of closed groups.
    pub collapsed: &'a HashSet<String>,
    /// "Show more" keys of expanded lists.
    pub expanded: &'a HashSet<String>,
    /// How many threads the collapsed single list shows.
    pub list_limit: usize,
    /// Rows a preview never hides: the open thread, the one being renamed,
    /// the one being dragged.
    pub keep: &'a HashSet<RowId>,
    /// This computer's device, whose group leads by device.
    pub local_device: Option<&'a str>,
    /// The project the filter names, whose heading shows without chats.
    pub filtered_group: Option<(String, String)>,
    /// Set in the multi-computer project layout, where project groups never
    /// collapse here: group keys whose merged project is expanded show every
    /// row, the rest preview.
    pub shared: Option<&'a HashSet<String>>,
}

/// One listed row.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub id: RowId,
    pub time: i64,
    pub status: ChatIndicator,
}

/// A user section: its members in placed order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Section {
    pub id: String,
    pub collapsed: bool,
    pub rows: Vec<Row>,
}

/// A device or project group, or the single list (`key: None`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Group {
    pub key: Option<(String, String)>,
    pub collapsed: bool,
    /// The rows it shows, local and cloud interleaved by time.
    pub rows: Vec<Row>,
    /// Rows it has, shown or not.
    pub total: usize,
    /// The "Show more" key and whether it is expanded, when the group is
    /// long enough to offer it.
    pub toggle: Option<(String, bool)>,
}

impl Group {
    pub(crate) fn name(&self) -> Option<&str> {
        self.key.as_ref().map(|(key, _)| key.as_str())
    }
}

/// The ordered sidebar.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Model {
    pub pinned: Vec<Row>,
    pub pinned_open: bool,
    pub sections: Vec<Section>,
    pub groups: Vec<Group>,
    /// The rows its previews keep.
    pub keep: HashSet<RowId>,
    shared: bool,
}

/// A device or project group's key among the collapsed groups.
pub(crate) fn collapse_key(organization: SidebarOrganization, group: &str) -> String {
    let organization = match organization {
        SidebarOrganization::ByDevice => "device",
        SidebarOrganization::ByProject => "project",
        SidebarOrganization::InOneList => "list",
    };
    format!("{organization}:{group}")
}

/// How many of `rows` a list previewed by `page` (its key and size) shows,
/// and its toggle. Rows past the preview that `keep` names extend it, with
/// every row above them, so other rows stay in place when search, keyboard
/// navigation or a drag reveals an older chat.
pub(crate) fn page(
    page: Option<(String, usize)>,
    expanded: &HashSet<String>,
    rows: &[Row],
    keep: &HashSet<RowId>,
) -> (usize, Option<(String, bool)>) {
    let total = rows.len();
    let Some((key, limit)) = page.filter(|(_, limit)| total > *limit) else {
        return (total, None);
    };
    if expanded.contains(&key) {
        return (total, Some((key, true)));
    }
    let shown = rows
        .iter()
        .rposition(|row| keep.contains(&row.id))
        .map_or(limit, |index| limit.max(index + 1));
    (shown, (shown < total).then_some((key, false)))
}

impl Model {
    pub(crate) fn new(input: Input) -> Self {
        let Input {
            organization,
            mut chats,
            clouds,
            pins,
            frozen_pins,
            pinned_open,
            sections,
            collapsed,
            expanded,
            list_limit,
            keep,
            local_device,
            filtered_group,
            shared,
        } = input;
        let pins = frozen_pins.unwrap_or(pins);
        let row = |entry: &Entry| Row {
            id: entry.id.clone(),
            time: entry.time,
            status: entry.status,
        };
        chats.sort_by(|left, right| {
            right
                .time
                .cmp(&left.time)
                .then_with(|| left.id.key().cmp(&right.id.key()))
        });
        let listed: HashSet<&str> = chats.iter().filter_map(|entry| entry.id.chat()).collect();
        let mut seen = HashSet::new();
        let pinned: Vec<Row> = pins
            .iter()
            .filter(|id| listed.contains(id.as_str()) && seen.insert(id.as_str()))
            .filter_map(|id| chats.iter().find(|entry| entry.id == **id))
            .map(row)
            .collect();
        let pinned_ids: HashSet<&str> = pins.iter().map(String::as_str).collect();
        let unpinned: Vec<&Entry> = chats
            .iter()
            .filter(|entry| entry.id.chat().is_none_or(|id| !pinned_ids.contains(id)))
            .collect();

        // Sections keep their placed order, as Pinned does, not activity order.
        let sections: Vec<Section> = sections
            .iter()
            .map(|section| Section {
                id: section.id.clone(),
                collapsed: section.collapsed,
                rows: section
                    .session_ids
                    .iter()
                    .filter_map(|id| unpinned.iter().find(|entry| entry.id == *id))
                    .map(|entry| row(entry))
                    .collect(),
            })
            .collect();
        let in_section: HashSet<&RowId> = sections
            .iter()
            .flat_map(|section| section.rows.iter().map(|row| &row.id))
            .collect();

        let mut groups: Vec<(Option<(String, String)>, Vec<&Entry>)> = Vec::new();
        for entry in unpinned
            .into_iter()
            .filter(|entry| !in_section.contains(&entry.id))
            .chain(&clouds)
        {
            let key = entry.group.as_ref().map(|(key, _)| key);
            match groups
                .iter_mut()
                .find(|(group, _)| group.as_ref().map(|(key, _)| key) == key)
            {
                Some((_, rows)) => rows.push(entry),
                None => groups.push((entry.group.clone(), vec![entry])),
            }
        }
        if organization == SidebarOrganization::ByProject
            && let Some((key, name)) = filtered_group
            && !groups
                .iter()
                .any(|(group, _)| group.as_ref().is_some_and(|(id, _)| *id == key))
        {
            groups.push((Some((key, name)), Vec::new()));
        }
        if organization == SidebarOrganization::ByDevice
            && let Some(local) = local_device
            && let Some(index) = groups
                .iter()
                .position(|(group, _)| group.as_ref().is_some_and(|(id, _)| id == local))
        {
            let local = groups.remove(index);
            groups.insert(0, local);
        }

        let groups = groups
            .into_iter()
            .map(|(key, entries)| {
                let name = key.as_ref().map(|(key, _)| key.as_str());
                // Local chats come first among equal times, as they sort.
                let mut entries = entries;
                entries.sort_by_key(|entry| std::cmp::Reverse(entry.time));
                let rows: Vec<Row> = entries.into_iter().map(row).collect();
                let collapse = name.map(|name| collapse_key(organization, name));
                let preview = match (shared, name) {
                    (Some(expanded), Some(name))
                        if organization == SidebarOrganization::ByProject =>
                    {
                        (!expanded.contains(name))
                            .then(|| ("shared-preview".to_owned(), PROJECT_PREVIEW))
                    }
                    _ => match organization {
                        SidebarOrganization::InOneList => {
                            Some((ALL_THREADS_KEY.to_owned(), list_limit))
                        }
                        _ => collapse.clone().map(|key| (key, PROJECT_PREVIEW)),
                    },
                };
                let (shown, mut toggle) = page(preview, expanded, &rows, keep);
                let total = rows.len();
                let mut rows = rows;
                let stretched = organization == SidebarOrganization::InOneList
                    && !matches!(toggle, Some((_, true)))
                    && shown > list_limit;
                if stretched {
                    // The single list is sized to end on the footer line. A kept
                    // row (the open thread) further down takes the preview's last
                    // places instead of stretching it, so "Show more" stays in view.
                    let kept = rows.iter().filter(|row| keep.contains(&row.id)).count();
                    let mut others = list_limit.saturating_sub(kept);
                    rows.retain(|row| {
                        if keep.contains(&row.id) {
                            return true;
                        }
                        let fits = others > 0;
                        others = others.saturating_sub(1);
                        fits
                    });
                    toggle = (rows.len() < total).then(|| (ALL_THREADS_KEY.to_owned(), false));
                } else {
                    rows.truncate(shown);
                }
                Group {
                    collapsed: shared.is_none()
                        && collapse.is_some_and(|key| collapsed.contains(&key)),
                    key,
                    rows,
                    total,
                    toggle,
                }
            })
            .collect();
        Self {
            pinned,
            pinned_open,
            sections,
            groups,
            keep: keep.clone(),
            shared: shared.is_some(),
        }
    }

    /// Every row a jump or cycle reaches, top to bottom: open pins, open
    /// sections, then each open group's shown rows.
    pub(crate) fn navigation(&self) -> Vec<RowId> {
        let pinned = self.pinned.iter().filter(|_| self.pinned_open);
        let sections = self
            .sections
            .iter()
            .filter(|section| !section.collapsed)
            .flat_map(|section| &section.rows);
        let groups = self
            .groups
            .iter()
            .filter(|group| !group.collapsed)
            .flat_map(|group| &group.rows);
        pinned
            .chain(sections)
            .chain(groups)
            .map(|row| row.id.clone())
            .collect()
    }

    /// The section a chat is placed in.
    pub(crate) fn section(&self, id: &str) -> Option<&Section> {
        self.sections.iter().find(|section| section.id == id)
    }

    /// This computer's parts of the multi-computer project layout, in the
    /// order it draws them. `merged` names the merged project a group
    /// joins.
    pub(crate) fn shared_parts(&self, merged: impl Fn(&str) -> String) -> Vec<SharedPart> {
        debug_assert!(self.shared);
        let mut parts = Vec::new();
        if !self.pinned.is_empty() {
            parts.push(SharedPart {
                place: SharedPlace::Pinned,
                time: i64::MIN,
                toggle: false,
                navigation: self
                    .pinned
                    .iter()
                    .filter(|_| self.pinned_open)
                    .map(|row| row.id.clone())
                    .collect(),
            });
        }
        for section in &self.sections {
            parts.push(SharedPart {
                place: SharedPlace::Section(section.id.clone()),
                time: i64::MIN,
                toggle: false,
                navigation: section
                    .rows
                    .iter()
                    .filter(|_| !section.collapsed)
                    .map(|row| row.id.clone())
                    .collect(),
            });
        }
        for group in &self.groups {
            let Some(name) = group.name() else {
                continue;
            };
            let project = merged(name);
            if group.rows.is_empty() {
                parts.push(SharedPart {
                    place: SharedPlace::Project(project, None),
                    time: i64::MIN,
                    toggle: false,
                    navigation: Vec::new(),
                });
                continue;
            }
            for row in &group.rows {
                parts.push(SharedPart {
                    place: SharedPlace::Project(project.clone(), Some(row.id.clone())),
                    time: row.time,
                    toggle: false,
                    navigation: vec![row.id.clone()],
                });
            }
            if group.toggle.is_some() {
                parts.push(SharedPart {
                    place: SharedPlace::Project(project, None),
                    time: i64::MIN,
                    toggle: true,
                    navigation: Vec::new(),
                });
            }
        }
        parts
    }
}

/// Where a part of the multi-computer project layout sits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SharedPlace {
    /// A computer's Pinned section, under the one Pinned group.
    Pinned,
    /// A computer's section, under its own group.
    Section(String),
    /// A row of a merged project, or (`None`) its heading alone.
    Project(String, Option<RowId>),
}

/// One computer's part of the multi-computer project layout.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SharedPart {
    pub place: SharedPlace,
    pub time: i64,
    /// Stands for the computer's "Show more": the merged group offers it.
    pub toggle: bool,
    pub navigation: Vec<RowId>,
}

/// A row on one computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComputerRow {
    pub computer: String,
    pub row: RowId,
}

impl ComputerRow {
    /// The same row: a cloud chat opens from whichever computer lists it.
    fn same(&self, other: &Self) -> bool {
        self.row == other.row && (self.computer == other.computer || self.row.is_cloud())
    }
}

/// The key of the one Pinned group in the multi-computer project layout.
pub(crate) const PINNED_GROUP: &str = "pinned";

/// A group of the multi-computer project layout.
#[derive(Debug, PartialEq)]
pub(crate) struct SharedGroup {
    /// `pinned`, a merged project, or `<computer>:custom:<section>`.
    pub key: String,
    /// The computer that introduced it, whose heading it wears.
    pub computer: String,
    pub project: bool,
    /// The parts it shows, as (computer index, part index).
    pub parts: Vec<(usize, usize)>,
    pub toggle: bool,
    pub expanded: bool,
    pub collapsed: bool,
    pub navigation: Vec<ComputerRow>,
}

/// Merge each computer's parts into the multi-computer project layout: one
/// group per project across computers, rows interleaved by time and
/// previewed together, a cloud chat listed once.
pub(crate) fn merge_shared(
    computers: &[(String, Vec<SharedPart>)],
    collapsed: &HashSet<String>,
    expanded: &HashSet<String>,
    keep: &[ComputerRow],
) -> Vec<SharedGroup> {
    let mut groups: Vec<SharedGroup> = Vec::new();
    let mut seen_clouds = HashSet::new();
    for (computer_index, (computer, parts)) in computers.iter().enumerate() {
        for (part_index, part) in parts.iter().enumerate() {
            let (key, project) = match &part.place {
                SharedPlace::Pinned => (PINNED_GROUP.to_owned(), false),
                SharedPlace::Section(id) => (format!("{computer}:custom:{id}"), false),
                SharedPlace::Project(project, row) => {
                    if row
                        .as_ref()
                        .is_some_and(|row| row.is_cloud() && !seen_clouds.insert(row.clone()))
                    {
                        continue;
                    }
                    (project.clone(), true)
                }
            };
            match groups.iter_mut().find(|group| group.key == key) {
                Some(group) => group.parts.push((computer_index, part_index)),
                None => groups.push(SharedGroup {
                    key,
                    computer: computer.clone(),
                    project,
                    parts: vec![(computer_index, part_index)],
                    toggle: false,
                    expanded: false,
                    collapsed: false,
                    navigation: Vec::new(),
                }),
            }
        }
    }
    // Pins lead the list even when only a later computer has any.
    groups.sort_by_key(|group| group.key != PINNED_GROUP);
    let part = |(computer, part): (usize, usize)| &computers[computer].1[part];
    for group in &mut groups {
        group.expanded = expanded.contains(&format!("shared:{}", group.key));
        group.collapsed = collapsed.contains(&format!("shared:{}", group.key));
        if group.project {
            group.toggle = group.parts.iter().any(|at| part(*at).toggle);
            group.parts.retain(|at| !part(*at).toggle);
            group
                .parts
                .sort_by_key(|at| std::cmp::Reverse(part(*at).time));
            let kept = group.parts.iter().rposition(|at| {
                let computer = &computers[at.0].0;
                part(*at).navigation.iter().any(|row| {
                    let target = ComputerRow {
                        computer: computer.clone(),
                        row: row.clone(),
                    };
                    keep.iter().any(|kept| target.same(kept))
                })
            });
            let limit = kept.map_or(PROJECT_PREVIEW, |index| PROJECT_PREVIEW.max(index + 1));
            group.toggle |= group.parts.len()
                > if group.expanded {
                    PROJECT_PREVIEW
                } else {
                    limit
                };
            if !group.expanded {
                group.parts.truncate(limit);
            }
        }
        if !group.collapsed {
            for at in &group.parts {
                group
                    .navigation
                    .extend(part(*at).navigation.iter().map(|row| ComputerRow {
                        computer: computers[at.0].0.clone(),
                        row: row.clone(),
                    }));
            }
        }
    }
    groups
}

/// Every row a jump or cycle reaches in the merged layout, top to bottom,
/// each once.
pub(crate) fn shared_navigation(groups: &[SharedGroup]) -> Vec<ComputerRow> {
    let mut navigation: Vec<ComputerRow> = Vec::new();
    for target in groups.iter().flat_map(|group| &group.navigation) {
        if !navigation.contains(target) {
            navigation.push(target.clone());
        }
    }
    navigation
}

/// Jump slots by row: the row's place in `navigation`.
pub(crate) fn jump_slots<'a>(
    navigation: impl IntoIterator<Item = &'a RowId>,
) -> HashMap<RowId, usize> {
    let mut slots = HashMap::new();
    for (slot, row) in navigation.into_iter().enumerate() {
        slots.entry(row.clone()).or_insert(slot);
    }
    slots
}

#[cfg(test)]
mod tests {

    use super::*;

    fn chat(id: &str, time: i64, group: Option<&str>) -> Entry {
        Entry {
            id: RowId::Chat(id.into()),
            time,
            status: ChatIndicator::Idle,
            group: group.map(|key| (key.into(), key.into())),
        }
    }

    fn cloud(workspace: &str, time: i64, group: Option<&str>) -> Entry {
        Entry {
            id: RowId::Cloud(workspace.into()),
            ..chat(workspace, time, group)
        }
    }

    fn section(id: &str, members: &[&str], collapsed: bool) -> SidebarSection {
        SidebarSection {
            id: id.into(),
            name: id.into(),
            session_ids: members.iter().map(|id| (*id).into()).collect(),
            collapsed,
        }
    }

    struct Fixture {
        organization: SidebarOrganization,
        chats: Vec<Entry>,
        clouds: Vec<Entry>,
        pins: Vec<String>,
        frozen: Option<Vec<String>>,
        pinned_open: bool,
        sections: Vec<SidebarSection>,
        collapsed: HashSet<String>,
        expanded: HashSet<String>,
        keep: HashSet<RowId>,
        local_device: Option<&'static str>,
        shared: Option<HashSet<String>>,
    }

    impl Fixture {
        fn new(organization: SidebarOrganization) -> Self {
            Self {
                organization,
                chats: Vec::new(),
                clouds: Vec::new(),
                pins: Vec::new(),
                frozen: None,
                pinned_open: true,
                sections: Vec::new(),
                collapsed: HashSet::new(),
                expanded: HashSet::new(),
                keep: HashSet::new(),
                local_device: None,
                shared: None,
            }
        }

        fn model(&self) -> Model {
            Model::new(Input {
                organization: self.organization,
                chats: self.chats.clone(),
                clouds: self.clouds.clone(),
                pins: &self.pins,
                frozen_pins: self.frozen.as_deref(),
                pinned_open: self.pinned_open,
                sections: &self.sections,
                collapsed: &self.collapsed,
                expanded: &self.expanded,
                list_limit: 7,
                keep: &self.keep,
                local_device: self.local_device,
                filtered_group: None,
                shared: self.shared.as_ref(),
            })
        }
    }

    fn keys(rows: &[RowId]) -> Vec<String> {
        rows.iter().map(RowId::key).collect()
    }

    /// The app was closed and opened again while a turn ran: no conversation
    /// follows the chat, so its row shows what the list says of it.
    #[test]
    fn a_cloud_row_shows_its_listed_turn_and_last_message() {
        let row = |turn: Option<&str>| {
            let mut raw = serde_json::json!({"workspaceId":"w","state":"ready",
                "createdAt":1,"updatedAt":2,"lastMessageAt":9});
            if let Some(turn) = turn {
                raw["turn"] = serde_json::json!(turn);
            }
            CloudRow::parse(&raw).unwrap()
        };
        let closed = crate::state::CloudChatActivity::default();
        assert_eq!(row(Some("running")).status(&closed), ChatIndicator::Working);
        assert_eq!(
            row(Some("waiting-input")).status(&closed),
            ChatIndicator::AwaitingInput
        );
        assert_eq!(row(None).status(&closed), ChatIndicator::Idle);
        assert_eq!(row(None).updated(), 9);
        // An open conversation that has not seen the turn never hides it.
        let open = crate::state::CloudChatActivity {
            live: Some(crate::state::CloudLiveActivity {
                online: true,
                ..Default::default()
            }),
            unseen: false,
        };
        assert_eq!(row(Some("running")).status(&open), ChatIndicator::Working);
        assert_eq!(
            row(Some("waiting-input")).status(&open),
            ChatIndicator::AwaitingInput
        );
        assert_eq!(row(None).status(&open), ChatIndicator::Idle);
        // A server from before the fields.
        let old = serde_json::json!({"workspaceId":"w","state":"ready","createdAt":1,
            "updatedAt":2});
        assert_eq!(CloudRow::parse(&old).unwrap().updated(), 2);
    }

    /// 2026-12-29: threads whose computer was refused read "working" for two
    /// days. The row stays at `provisioning`, with the refusal beside it.
    #[test]
    fn a_refused_start_is_failed_not_working() {
        let status = |raw: serde_json::Value| {
            CloudRow::parse(&raw)
                .unwrap()
                .status(&crate::state::CloudChatActivity::default())
        };
        let mut row = serde_json::json!({"workspaceId":"w","state":"provisioning",
            "desiredState":"ready","createdAt":1,"updatedAt":2});
        assert_eq!(status(row.clone()), ChatIndicator::Working, "starting");
        row["allocationRecovery"] = serde_json::json!({"state":"rejected",
            "reason":"no-computer","retryAvailable":true,"operationId":"op"});
        assert_eq!(status(row.clone()), ChatIndicator::Errored);
        // The message that waits for the computer is no running turn.
        row["turn"] = serde_json::json!("running");
        assert_eq!(status(row.clone()), ChatIndicator::Errored);
        // Asked for again.
        row["allocationRecovery"] = serde_json::Value::Null;
        assert_eq!(status(row), ChatIndicator::Working);
    }

    #[test]
    fn row_ids_read_back_their_string_form() {
        for id in [
            RowId::Chat("chat-1".into()),
            RowId::Cloud("task-1".into()),
            RowId::Launch("draft".into()),
        ] {
            assert_eq!(RowId::parse(&id.key()), id);
        }
        assert_eq!(
            RowId::parse("cloud:launch:draft"),
            RowId::Launch("draft".into())
        );
        assert_eq!(RowId::parse("cloud:task"), RowId::Cloud("task".into()));
    }

    // Local and cloud rows of one project interleave by time; local first
    // on a tie, and the preview counts both.
    #[test]
    fn local_and_cloud_rows_interleave_by_time() {
        let mut fixture = Fixture::new(SidebarOrganization::ByProject);
        fixture.chats = vec![chat("a", 50, Some("p")), chat("b", 10, Some("p"))];
        fixture.clouds = vec![
            cloud("c", 60, Some("p")),
            cloud("d", 50, Some("p")),
            cloud("e", 5, Some("p")),
        ];
        let model = fixture.model();
        assert_eq!(
            keys(&model.navigation()),
            ["cloud:c", "a", "cloud:d", "b"],
            "the group previews its first four of five rows"
        );
        assert_eq!(model.groups[0].total, 5);
        assert_eq!(model.groups[0].toggle, Some(("project:p".into(), false)));
    }

    // Pins lead in pin order and leave their groups; a closed Pinned keeps
    // them out of the keyboard order.
    #[test]
    fn pins_lead_in_pin_order_and_close_with_their_section() {
        let mut fixture = Fixture::new(SidebarOrganization::InOneList);
        fixture.chats = vec![chat("a", 3, None), chat("b", 2, None), chat("c", 1, None)];
        fixture.pins = vec!["c".into(), "missing".into(), "a".into()];
        assert_eq!(keys(&fixture.model().navigation()), ["c", "a", "b"]);
        fixture.pinned_open = false;
        assert_eq!(keys(&fixture.model().navigation()), ["b"]);
    }

    // Sections show their members in placed order; a collapsed section
    // keeps its rows for its disclosure but drops out of keyboard order.
    #[test]
    fn sections_keep_placed_order_and_collapse_out_of_navigation() {
        let mut fixture = Fixture::new(SidebarOrganization::InOneList);
        fixture.chats = vec![chat("a", 3, None), chat("b", 2, None), chat("c", 1, None)];
        fixture.sections = vec![section("s", &["c", "a"], false)];
        assert_eq!(keys(&fixture.model().navigation()), ["c", "a", "b"]);
        fixture.sections[0].collapsed = true;
        let model = fixture.model();
        assert_eq!(keys(&model.navigation()), ["b"]);
        assert_eq!(model.section("s").unwrap().rows.len(), 2);
    }

    // A collapsed group draws its rows inside the closed disclosure but no
    // jump or cycle reaches them.
    #[test]
    fn collapsed_groups_leave_navigation() {
        let mut fixture = Fixture::new(SidebarOrganization::ByDevice);
        fixture.chats = vec![chat("a", 2, Some("d1")), chat("b", 1, Some("d2"))];
        fixture
            .collapsed
            .insert(collapse_key(SidebarOrganization::ByDevice, "d1"));
        let model = fixture.model();
        assert_eq!(keys(&model.navigation()), ["b"]);
        assert!(model.groups[0].collapsed);
        assert_eq!(model.groups[0].rows.len(), 1);
    }

    // The single list is sized to the sidebar: an open thread below the
    // preview takes its last place, so "Show more" stays in view.
    #[test]
    fn a_kept_row_takes_the_single_lists_last_place() {
        let mut fixture = Fixture::new(SidebarOrganization::InOneList);
        fixture.chats = (0..12)
            .map(|index| chat(&format!("c{index}"), 20 - index, None))
            .collect();
        fixture.keep.insert(RowId::Chat("c10".into()));
        let model = fixture.model();
        assert_eq!(
            keys(&model.navigation()),
            ["c0", "c1", "c2", "c3", "c4", "c5", "c10"]
        );
        assert_eq!(
            model.groups[0].toggle,
            Some((ALL_THREADS_KEY.into(), false))
        );
        fixture.keep = [RowId::Chat("c11".into())].into();
        let model = fixture.model();
        assert_eq!(model.groups[0].rows.len(), 7);
        assert_eq!(
            model.groups[0].toggle,
            Some((ALL_THREADS_KEY.into(), false))
        );
    }

    // The open thread is never paged away: the preview grows to it, with
    // every row above it.
    #[test]
    fn a_kept_row_extends_the_preview() {
        let mut fixture = Fixture::new(SidebarOrganization::ByProject);
        fixture.chats = (0..6)
            .map(|index| chat(&format!("c{index}"), 10 - index, Some("p")))
            .collect();
        fixture.keep.insert(RowId::Chat("c5".into()));
        let model = fixture.model();
        assert_eq!(model.groups[0].rows.len(), 6);
        assert_eq!(model.groups[0].toggle, None);
        fixture.keep.clear();
        fixture
            .expanded
            .insert(collapse_key(SidebarOrganization::ByProject, "p"));
        let model = fixture.model();
        assert_eq!(model.groups[0].rows.len(), 6);
        assert_eq!(model.groups[0].toggle, Some(("project:p".into(), true)));
    }

    fn shared(fixture: &Fixture) -> Vec<SharedPart> {
        fixture
            .model()
            .shared_parts(|group| format!("repo:{group}"))
    }

    // 4a993d86: one project across computers is one group, rows from both
    // interleaved by time and previewed together; a collapsed project
    // leaves keyboard order.
    #[test]
    fn computers_merge_into_one_project() {
        let mut here = Fixture::new(SidebarOrganization::ByProject);
        here.shared = Some(HashSet::new());
        here.chats = vec![chat("h1", 10, Some("p")), chat("h2", 4, Some("p"))];
        let mut there = Fixture::new(SidebarOrganization::ByProject);
        there.shared = Some(HashSet::new());
        there.chats = vec![
            chat("t1", 8, Some("p")),
            chat("t2", 6, Some("p")),
            chat("t3", 2, Some("p")),
        ];
        let computers = vec![
            ("local".to_owned(), shared(&here)),
            ("mac".to_owned(), shared(&there)),
        ];
        let groups = merge_shared(&computers, &HashSet::new(), &HashSet::new(), &[]);
        assert_eq!(groups.len(), 1);
        assert!(groups[0].toggle);
        let order: Vec<_> = shared_navigation(&groups)
            .into_iter()
            .map(|target| format!("{}/{}", target.computer, target.row.key()))
            .collect();
        assert_eq!(order, ["local/h1", "mac/t1", "mac/t2", "local/h2"]);

        let collapsed = HashSet::from(["shared:repo:p".to_owned()]);
        let groups = merge_shared(&computers, &collapsed, &HashSet::new(), &[]);
        assert!(shared_navigation(&groups).is_empty());
    }

    // A cloud chat two computers list shows once, under the first.
    #[test]
    fn a_cloud_row_two_computers_list_shows_once() {
        let mut here = Fixture::new(SidebarOrganization::ByProject);
        here.shared = Some(HashSet::new());
        here.clouds = vec![cloud("task", 5, Some("p"))];
        let mut there = Fixture::new(SidebarOrganization::ByProject);
        there.shared = Some(HashSet::new());
        there.clouds = vec![cloud("task", 5, Some("p"))];
        there.chats = vec![chat("t1", 1, Some("p"))];
        let computers = vec![
            ("local".to_owned(), shared(&here)),
            ("mac".to_owned(), shared(&there)),
        ];
        let groups = merge_shared(&computers, &HashSet::new(), &HashSet::new(), &[]);
        let order: Vec<_> = shared_navigation(&groups)
            .into_iter()
            .map(|target| format!("{}/{}", target.computer, target.row.key()))
            .collect();
        assert_eq!(order, ["local/cloud:task", "mac/t1"]);
    }

    // Each computer's Pinned joins one Pinned group, and its sections stay
    // its own.
    #[test]
    fn pinned_merge_and_sections_stay_per_computer() {
        let mut here = Fixture::new(SidebarOrganization::ByProject);
        here.shared = Some(HashSet::new());
        here.chats = vec![chat("pin", 1, Some("p")), chat("member", 2, Some("p"))];
        here.pins = vec!["pin".into()];
        here.sections = vec![section("s", &["member"], false)];
        let mut there = Fixture::new(SidebarOrganization::ByProject);
        there.shared = Some(HashSet::new());
        there.chats = vec![chat("pin2", 1, Some("p"))];
        there.pins = vec!["pin2".into()];
        let computers = vec![
            ("local".to_owned(), shared(&here)),
            ("mac".to_owned(), shared(&there)),
        ];
        let groups = merge_shared(&computers, &HashSet::new(), &HashSet::new(), &[]);
        let keys: Vec<_> = groups.iter().map(|group| group.key.as_str()).collect();
        assert_eq!(keys, ["pinned", "local:custom:s"]);
        let order: Vec<_> = shared_navigation(&groups)
            .into_iter()
            .map(|target| target.row.key())
            .collect();
        assert_eq!(order, ["pin", "pin2", "member"]);
    }

    #[test]
    fn pinned_leads_when_only_a_later_computer_has_pins() {
        let mut here = Fixture::new(SidebarOrganization::ByProject);
        here.shared = Some(HashSet::new());
        here.chats = vec![chat("a", 2, Some("p"))];
        let mut there = Fixture::new(SidebarOrganization::ByProject);
        there.shared = Some(HashSet::new());
        there.chats = vec![chat("pin", 1, Some("p")), chat("b", 1, Some("q"))];
        there.pins = vec!["pin".into()];
        let computers = vec![
            ("local".to_owned(), shared(&here)),
            ("mac".to_owned(), shared(&there)),
        ];
        let groups = merge_shared(&computers, &HashSet::new(), &HashSet::new(), &[]);
        let keys: Vec<_> = groups.iter().map(|group| group.key.as_str()).collect();
        assert_eq!(keys, ["pinned", "repo:p", "repo:q"]);
    }
}

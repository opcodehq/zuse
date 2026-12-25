//! Spaces sidebar: the space-filter dropdown (searchable, with "All projects"),
//! the filtered Sessions list, and the add-space palette (device
//! tabs + filtered folder browser).
//!
//! A space = a synced (device, folder) pair. Spaces stopped being a
//! navigation spine when tabs went device-local: the dropdown only FILTERS
//! the sidebar's session list (never the tab strip) and hosts space
//! management (add via the palette; rename/delete via row context menus).
//! Child module of `shell` so it renders straight off `Shell`'s private state.

use super::*;
use crate::localization::message as tr;
use crate::pickers::{
    breadcrumbs, browser_rows, completion_prefix_len, folder_path_key, parent_path,
    same_folder_path,
};
use gpui::{FocusHandle, Window};
use std::collections::HashSet;
use zuse_i18n::messages as msg;
use zuse_protocol::{
    ChatIndicator, Device, DriveEntry, DriveListing, FolderListing, HomeFolderMatch,
    HomeFolderSearchResult, SearchHomeFoldersRequest, Space,
};

/// Move only the dragged pin. Every other pin, including hidden/archived pins,
/// keeps its relative order; no other position needs to be written.
pub(super) fn reorder_visible_pins(
    pinned_ids: &[String],
    visible_ids: &[String],
    from: usize,
    to: usize,
) -> Vec<String> {
    if from >= visible_ids.len() || to >= visible_ids.len() || from == to {
        return pinned_ids.to_vec();
    }

    let moved = &visible_ids[from];
    let anchor = &visible_ids[to];
    let mut result: Vec<_> = pinned_ids
        .iter()
        .filter(|id| *id != moved)
        .cloned()
        .collect();
    let Some(index) = result.iter().position(|id| id == anchor) else {
        return pinned_ids.to_vec();
    };
    result.insert(index + usize::from(from < to), moved.clone());
    result
}

/// Remove only ids absent from the workspace. Archived sessions remain known
/// so unarchiving restores their local pin and position.
pub(super) fn retain_known_pins(
    pinned_ids: &mut Vec<String>,
    known_chat_ids: &HashSet<String>,
) -> bool {
    let before = pinned_ids.len();
    let mut seen = HashSet::new();
    pinned_ids.retain(|id| known_chat_ids.contains(id) && seen.insert(id.clone()));
    pinned_ids.len() != before
}

/// Convert viewport coordinates to the first pinned row, below its disclosure.
fn pinned_session_pointer_y(pointer_y: f32, viewport_top: f32, scroll_top: f32) -> f32 {
    pointer_y - viewport_top + scroll_top
        - super::SIDEBAR_LIST_PAD_TOP
        - SIDEBAR_DISCLOSURE_HEADER_HEIGHT
        - SIDEBAR_DISCLOSURE_BODY_INSET
}

/// Hit testing shares the exact row metrics used by layout, including mixed PR rows.
pub(super) fn row_drop_index(y: f32, heights: &[f32], clamp: bool) -> Option<usize> {
    if heights.is_empty() {
        return None;
    }
    let total =
        heights.iter().sum::<f32>() + heights.len().saturating_sub(1) as f32 * SIDEBAR_LIST_GAP;
    if !clamp && !(0.0..=total).contains(&y) {
        return None;
    }
    let mut bottom = 0.0;
    for (index, height) in heights.iter().enumerate() {
        bottom += height + SIDEBAR_LIST_GAP;
        if y < bottom {
            return Some(index);
        }
    }
    Some(heights.len() - 1)
}

/// A drop can change pin membership or pinned order, never activity ordering.
fn sidebar_session_drop_pins(
    saved: &[String],
    visible: &[String],
    chat_id: &str,
    target: SidebarSessionDrop,
) -> Vec<String> {
    let mut next = saved.to_vec();
    match target {
        SidebarSessionDrop::Regular | SidebarSessionDrop::Section(_) => {
            next.retain(|id| id != chat_id)
        }
        SidebarSessionDrop::Pinned(index) => {
            if let Some(from) = visible.iter().position(|id| id == chat_id) {
                return reorder_visible_pins(saved, visible, from, index.min(visible.len() - 1));
            }
            if saved.iter().any(|id| id == chat_id) {
                return next;
            }
            let insertion = visible
                .get(index)
                .and_then(|anchor| next.iter().position(|id| id == anchor))
                .or_else(|| {
                    visible
                        .last()
                        .and_then(|anchor| next.iter().position(|id| id == anchor))
                        .map(|ix| ix + 1)
                })
                .unwrap_or(next.len());
            next.insert(insertion, chat_id.to_owned());
        }
    }
    next
}

/// Preview geometry only: regular ordering is never persisted by a drag.
fn sidebar_gap_offset(row: usize, source: Option<usize>, boundary: usize, height: f32) -> f32 {
    match source {
        Some(source) if row == source => 0.0,
        Some(source) if row < source && row >= boundary => height,
        Some(source) if row > source && row < boundary => -height,
        None if row >= boundary => height,
        _ => 0.0,
    }
}

pub(super) fn pinned_drag_scroll_delta(
    pointer_y: f32,
    viewport_top: f32,
    viewport_bottom: f32,
) -> f32 {
    if viewport_bottom <= viewport_top {
        return 0.0;
    }
    if pointer_y < viewport_top + super::SIDEBAR_DRAG_SCROLL_BAND {
        let penetration = ((viewport_top + super::SIDEBAR_DRAG_SCROLL_BAND - pointer_y)
            / super::SIDEBAR_DRAG_SCROLL_BAND)
            .clamp(0.0, 1.0);
        -super::SIDEBAR_DRAG_SCROLL_MAX * penetration
    } else if pointer_y > viewport_bottom - super::SIDEBAR_DRAG_SCROLL_BAND {
        let penetration = ((pointer_y - (viewport_bottom - super::SIDEBAR_DRAG_SCROLL_BAND))
            / super::SIDEBAR_DRAG_SCROLL_BAND)
            .clamp(0.0, 1.0);
        super::SIDEBAR_DRAG_SCROLL_MAX * penetration
    } else {
        0.0
    }
}

#[cfg(test)]
mod pinned_session_tests {
    fn pin_change(id: &str) -> zuse_protocol::SidebarPinChange {
        zuse_protocol::SidebarPinChange::Pin {
            session_id: id.into(),
            after: None,
            before: None,
        }
    }

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    fn pin_test_shell(
        cx: &mut gpui::TestAppContext,
        path: &std::path::Path,
    ) -> gpui::WindowHandle<super::Shell> {
        use super::*;
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
        });
        cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    target: None,
                    data_dir: path.into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: zuse_protocol::HarnessId::Mock,
                },
                cx,
            )
        })
    }

    fn remote_pin_state(state: &mut super::AppState, synced: bool, initialized: bool) {
        state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Synced);
        state.auth = Some(zuse_protocol::AuthState::SignedIn {
            user: zuse_protocol::UserProfile {
                id: "user".into(),
                email: "test@example.com".into(),
                name: None,
            },
            org_id: Some("org".into()),
        });
        state.sidebar_preferences.synced = synced;
        state.sidebar_preferences.initialized = initialized;
    }

    /// The next sidebar write on the wire. The engine also sends unrelated
    /// reads (account status and the like) as the shell settles; the tests
    /// below are about the ordering and count of writes only.
    fn next_write(
        requests: &mut tokio::sync::mpsc::Receiver<String>,
    ) -> Result<String, tokio::sync::mpsc::error::TryRecvError> {
        loop {
            let request = requests.try_recv()?;
            if serde_json::from_str::<serde_json::Value>(&request)
                .is_ok_and(|frame| frame["method"] == "Mutate")
            {
                return Ok(request);
            }
        }
    }

    fn pin_test_engine() -> (
        crate::state::EngineHandle,
        tokio::sync::mpsc::Receiver<String>,
        tokio::sync::mpsc::Sender<String>,
    ) {
        let (out, requests) = tokio::sync::mpsc::channel(16);
        let (replies, inbound) = tokio::sync::mpsc::channel(16);
        (
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(out, inbound)),
            requests,
            replies,
        )
    }

    fn pin_snapshot(revision: u64, pins: &[&str]) -> zuse_protocol::SidebarPreferencesState {
        zuse_protocol::SidebarPreferencesState {
            sections: vec![],
            revision,
            synced: true,
            initialized: true,
            pinned_session_ids: ids(pins),
            ..Default::default()
        }
    }

    #[gpui::test]
    fn sidebar_optimistic_writes_preserve_newer_edits_and_watch_state_on_failure(
        cx: &mut gpui::TestAppContext,
    ) {
        // RPC completion (including channel closure during teardown) must wake
        // GPUI on the deterministic test scheduler's owning thread.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (engine, mut requests, _replies) = pin_test_engine();
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        let write_id = window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    remote_pin_state(state, false, true);
                    state.sidebar_preferences = pin_snapshot(1, &["original"]);
                    state.set_test_engine(engine);
                });
                let key = shell
                    .active_sidebar_pin_profile_key(&shell.own_rows(), cx)
                    .unwrap();
                assert!(shell.apply_sidebar_pin_change(
                    &shell.own_rows(),
                    key.clone(),
                    pin_change("first"),
                    cx
                ));
                assert!(shell.apply_sidebar_pin_change(
                    &shell.own_rows(),
                    key,
                    pin_change("second"),
                    cx
                ));
                assert_eq!(
                    shell.active_sidebar_pins(&shell.own_rows(), cx),
                    ids(&["original", "first", "second"])
                );
                assert_eq!(
                    shell.state.read(cx).sidebar_preferences.pinned_session_ids,
                    ids(&["original"])
                );
                assert!(
                    shell.mutate_task.is_none(),
                    "pin writes cannot be cancelled by generic sidebar mutations"
                );
                shell
                    .rows_ref(crate::computers::LOCAL)
                    .unwrap()
                    .pin_write
                    .as_ref()
                    .unwrap()
                    .id
            })
            .unwrap();
        cx.run_until_parked();
        let request: serde_json::Value =
            serde_json::from_str(&next_write(&mut requests).unwrap()).unwrap();
        assert_eq!(
            request["params"]["change"],
            serde_json::to_value(pin_change("first")).unwrap()
        );
        assert!(
            next_write(&mut requests).is_err(),
            "only one write may be in flight"
        );
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.apply_sidebar_preferences(pin_snapshot(7, &["remote"]));
                });
                assert_eq!(
                    shell.finish_sidebar_pin_write(
                        &shell.own_rows(),
                        write_id,
                        Err("rejected".into()),
                        cx
                    ),
                    Some(pin_change("second"))
                );
                assert_eq!(
                    shell.active_sidebar_pins(&shell.own_rows(), cx),
                    ids(&["remote", "second"]),
                    "an older failure must not roll back a newer drop"
                );
                assert_eq!(
                    shell.finish_sidebar_pin_write(
                        &shell.own_rows(),
                        write_id,
                        Err("rejected".into()),
                        cx
                    ),
                    None
                );
                assert_eq!(
                    shell.active_sidebar_pins(&shell.own_rows(), cx),
                    ids(&["remote"]),
                    "failure restores latest observed state, not the old backup"
                );
                assert!(
                    shell
                        .sidebar_notice
                        .as_deref()
                        .unwrap()
                        .contains("Couldn't save sidebar changes")
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn sidebar_write_replies_cannot_cross_profile_or_engine_boundaries(
        cx: &mut gpui::TestAppContext,
    ) {
        // RPC completion (including channel closure during teardown) must wake
        // GPUI on the deterministic test scheduler's owning thread.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        for change_profile in [true, false] {
            let (engine, _requests, _replies) = pin_test_engine();
            let (replacement, _other_requests, _other_replies) = pin_test_engine();
            window
                .update(cx, |shell, _, cx| {
                    shell.state.update(cx, |state, _| {
                        remote_pin_state(state, true, true);
                        state.set_test_engine(engine);
                    });
                    let key = shell
                        .active_sidebar_pin_profile_key(&shell.own_rows(), cx)
                        .unwrap();
                    shell.apply_sidebar_pin_change(
                        &shell.own_rows(),
                        key,
                        pin_change("pending"),
                        cx,
                    );
                    let id = shell
                        .rows_ref(crate::computers::LOCAL)
                        .unwrap()
                        .pin_write
                        .as_ref()
                        .unwrap()
                        .id;
                    shell.state.update(cx, |state, _| {
                        if change_profile {
                            state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Local);
                        } else {
                            state.set_test_engine(replacement);
                        }
                        state.sidebar_preferences = pin_snapshot(0, &["new-runtime"]);
                    });
                    shell.finish_sidebar_pin_write(
                        &shell.own_rows(),
                        id,
                        Ok(pin_snapshot(99, &["old-runtime"])),
                        cx,
                    );
                    assert_eq!(
                        shell.state.read(cx).sidebar_preferences.pinned_session_ids,
                        ids(&["new-runtime"])
                    );
                    assert!(
                        shell
                            .rows_ref(crate::computers::LOCAL)
                            .and_then(|r| r.pin_write.as_ref())
                            .is_none()
                    );
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn sidebar_preferences_arriving_before_chats_never_prune_live_pins(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let window = pin_test_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.apply_chats(vec![]);
                    remote_pin_state(state, true, true);
                    state.sidebar_preferences.pinned_session_ids = ids(&["live-remote"]);
                });
                shell.on_state_changed(&shell.state.clone(), cx);
                assert_eq!(
                    shell.active_sidebar_pins(&shell.own_rows(), cx),
                    ids(&["live-remote"])
                );
                assert!(shell.mutate_task.is_none());
            })
            .unwrap();
    }
}

pub(super) fn pinned_drag_scroll_step(
    drag_active: bool,
    loop_generation: u64,
    drag_generation: u64,
    current: f32,
    max: f32,
    delta: f32,
) -> Option<f32> {
    if !drag_active || loop_generation != drag_generation || delta == 0.0 {
        return None;
    }
    let next = (current + delta).clamp(0.0, max.max(0.0));
    (next != current).then_some(next)
}

pub(super) fn pinned_drag_snapshot_is_valid(
    dragged_id: &str,
    snapshot_ids: &[String],
    current_ids: &[String],
) -> bool {
    snapshot_ids.iter().any(|id| id == dragged_id) && snapshot_ids == current_ids
}

pub(super) struct ActiveChatRow {
    status: ChatIndicator,
    chat: zuse_protocol::Chat,
    pub(super) folder: String,
    pub(super) branch: Option<String>,
    pub(super) change_request: Option<zuse_protocol::ChangeRequestSummary>,
}

/// Threads the single list shows before its first measure; after that it
/// shows as many as fit above the sidebar footer ([`super::sidebar_fit`]).
const ALL_THREAD_PREVIEW: usize = 7;
pub(super) const SHOW_MORE_THREADS_HEIGHT: f32 = 28.0;

/// The time a chat sorts by in the sidebar, in epoch milliseconds.
fn sidebar_sort_time(sort: SidebarSort, chat: &zuse_protocol::Chat) -> i64 {
    match sort {
        SidebarSort::Created => chat.created_at,
        SidebarSort::LastUpdated => chat.last_message_at.unwrap_or(chat.created_at),
    }
    .timestamp_millis()
}

/// What the Standard sidebar lists: its [`sidebar_model::Model`] and the
/// chats and cloud rows the model names.
pub(super) struct SidebarListing {
    pub(super) model: sidebar_model::Model,
    pub(super) chats: std::collections::HashMap<String, (ChatIndicator, zuse_protocol::Chat)>,
    pub(super) clouds: std::collections::HashMap<RowId, sidebar_model::CloudRow>,
    pub(super) cloud_groups: Vec<super::cloud_sidebar::CloudSidebarGroup>,
    pub(super) sections: Vec<zuse_protocol::SidebarSection>,
}

/// The space-filter dropdown, `Some` while open. The same searchable-menu
/// recipe as the composer's ref picker: filter input on top
/// (`PaletteSearch` context so ↑↓/⏎ bubble to the card), ranked substring
/// rows, keyboard highlight.
pub(super) struct SpacesMenu {
    search: Entity<ComposerInput>,
    /// Keyboard highlight — an index into [`Shell::spaces_menu_rows`], or
    /// that list's length when the pinned "New project" footer holds it.
    active: usize,
    /// Tracked on the card — puts it on the keyboard dispatch path while the
    /// search input holds focus (the structure every working picker uses).
    focus: FocusHandle,
    list_scroll: gpui::ScrollHandle,
    _search_events: Subscription,
}

pub(super) struct SidebarViewMenu {
    submenu: Option<usize>,
    submenu_active: Option<usize>,
    submenu_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    submenu_on_left: bool,
    hover_intent: popover::HoverIntent<usize>,
    /// Keyboard cursor. Mouse-opened menus start without one so the persisted
    /// radio/check state is the only selection signal until an arrow key is
    /// pressed.
    active: Option<usize>,
    focus: FocusHandle,
}

struct SidebarViewOptionsTooltip;

impl Render for SidebarViewOptionsTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::tooltip::chip(tr(cx, msg::native::view_options), Theme::of(cx))
    }
}

#[derive(Clone, Copy)]
enum SidebarViewRow {
    /// The layout choice (device-local): the Standard tree or Activity.
    LayoutStandard,
    LayoutActivity,
    ShowWorking,
    ByProject,
    Compact,
    ShowProjectIcon,
    ShowProjectLabel,
    ByDevice,
    InOneList,
    LastUpdated,
    Created,
    ShowBranch,
    ShowPullRequest,
    ShowHarness,
    ShowProjectFilter,
    DensityCompact,
    DensityDetailed,
}

impl SidebarViewRow {
    /// Radio choices dismiss their submenu after selection. Show toggles
    /// stay open for batch changes.
    fn closes_submenu(self) -> bool {
        matches!(
            self,
            Self::LastUpdated | Self::Created | Self::DensityCompact | Self::DensityDetailed
        )
    }
}

/// One top-level row of the view options card, in keyboard order.
#[derive(Clone, Copy)]
enum SidebarViewItem {
    /// A direct choice: a View radio or a secondary toggle.
    Row(SidebarViewRow),
    /// A submenu trigger: an index into [`SIDEBAR_VIEW_GROUPS`].
    Group(usize),
    CreateSection,
}

const SIDEBAR_VIEW_ITEMS: [SidebarViewItem; 9] = [
    SidebarViewItem::Row(SidebarViewRow::ByProject),
    SidebarViewItem::Row(SidebarViewRow::InOneList),
    SidebarViewItem::Row(SidebarViewRow::LayoutStandard),
    SidebarViewItem::Row(SidebarViewRow::LayoutActivity),
    SidebarViewItem::Group(0),
    SidebarViewItem::Group(1),
    SidebarViewItem::Row(SidebarViewRow::ByDevice),
    SidebarViewItem::Row(SidebarViewRow::Compact),
    SidebarViewItem::CreateSection,
];

const SIDEBAR_VIEW_GROUPS: [(&str, std::ops::Range<usize>); 3] =
    [("Sort", 0..2), ("Show", 2..8), ("Density", 8..10)];

/// The Density submenu, which takes the Compact toggle's place in the
/// Projects and Devices views.
const SIDEBAR_VIEW_DENSITY_GROUP: usize = 2;

const SIDEBAR_VIEW_ROWS: [SidebarViewRow; 10] = [
    SidebarViewRow::LastUpdated,
    SidebarViewRow::Created,
    SidebarViewRow::ShowBranch,
    SidebarViewRow::ShowPullRequest,
    SidebarViewRow::ShowHarness,
    SidebarViewRow::ShowProjectIcon,
    SidebarViewRow::ShowProjectLabel,
    SidebarViewRow::ShowProjectFilter,
    SidebarViewRow::DensityCompact,
    SidebarViewRow::DensityDetailed,
];

fn sidebar_view_item_count(layout: zuse_protocol::activity::SidebarLayout) -> usize {
    if layout == zuse_protocol::activity::SidebarLayout::Activity {
        3
    } else {
        SIDEBAR_VIEW_ITEMS.len()
    }
}

fn sidebar_view_item(
    item: usize,
    organization: SidebarOrganization,
    layout: zuse_protocol::activity::SidebarLayout,
) -> Option<SidebarViewItem> {
    if layout == zuse_protocol::activity::SidebarLayout::Activity && item == 2 {
        return Some(SidebarViewItem::Row(SidebarViewRow::ShowWorking));
    }
    let index = if layout == zuse_protocol::activity::SidebarLayout::Activity {
        item + 2
    } else {
        item
    };
    match SIDEBAR_VIEW_ITEMS.get(index)? {
        SidebarViewItem::Row(SidebarViewRow::Compact)
            if organization != SidebarOrganization::InOneList =>
        {
            Some(SidebarViewItem::Group(SIDEBAR_VIEW_DENSITY_GROUP))
        }
        entry => Some(*entry),
    }
}

/// The submenu a top-level view options row opens, if it is a trigger.
fn sidebar_view_group(
    item: usize,
    organization: SidebarOrganization,
    layout: zuse_protocol::activity::SidebarLayout,
) -> Option<&'static (&'static str, std::ops::Range<usize>)> {
    match sidebar_view_item(item, organization, layout) {
        Some(SidebarViewItem::Group(group)) => SIDEBAR_VIEW_GROUPS.get(group),
        _ => None,
    }
}

// list items stay tightly related at 2px, while section boundaries use 12px
// (well over 2x the intra-list gap). Disclosure content gets a small 4px
// handoff from its header without leaving dead space while collapsed.
const SIDEBAR_SECTION_GAP: f32 = 12.0;
pub(super) const SIDEBAR_DISCLOSURE_HEADER_HEIGHT: f32 = 28.0;
/// Gap above each project group: projects read as one compact list.
pub(super) const SIDEBAR_PROJECT_GAP: f32 = 2.0;
/// Repository avatars on project headings and one-list session rows.
pub(super) const SIDEBAR_PROJECT_AVATAR_SIZE: f32 = 20.0;
/// Horizontal inset of a project heading's avatar and actions; session
/// washes under the heading start and end on these same edges.
pub(super) const SIDEBAR_HEADER_PAD_X: f32 = Theme::SPACE_SM;
pub(super) const SIDEBAR_DISCLOSURE_BODY_INSET: f32 = 4.0;

/// The organization a View choice selects.
fn organization_for(row: SidebarViewRow) -> SidebarOrganization {
    match row {
        SidebarViewRow::ByDevice => SidebarOrganization::ByDevice,
        SidebarViewRow::InOneList => SidebarOrganization::InOneList,
        _ => SidebarOrganization::ByProject,
    }
}

/// The sidebar group a project filter keeps on screen even when the project
/// has no chats yet; `None` without a filter or for a projectless folder.
fn filtered_project_group(state: &AppState, filter: Option<&str>) -> Option<(String, String)> {
    let space = state
        .space_row(filter?)
        .filter(|space| !zuse_protocol::projectless::is_projectless_cwd(Some(&space.path)))?;
    Some((
        zuse_protocol::view::project_key(space),
        space.display_name().to_owned(),
    ))
}

/// Project-mode group of a chat as (key, label). Projects sharing a
/// repository identity fold into one group named for their representative
/// space; project-less sessions group per device as "No project".
fn sidebar_project_group(state: &AppState, chat: &zuse_protocol::Chat) -> (String, String) {
    match state.space_for_chat(chat) {
        Some(space) => (
            zuse_protocol::view::project_key(space),
            state.representative_space(space).display_name().to_string(),
        ),
        None => match chat.space_id.clone() {
            Some(space_id) => (space_id, "?".to_string()),
            None => (format!("home:{}", chat.device_id), "No project".to_string()),
        },
    }
}

/// Shared quiet rule for sidebar groups and palette sections.
pub(super) fn sidebar_separator(theme: &Theme) -> gpui::Div {
    div().h(px(1.0)).bg(theme.border.opacity(0.6))
}

/// `icon` leads the label — a project group's icon, which its rows then omit.
/// Every sidebar section's header (Pinned, Sessions, Archived, project
/// groups and custom sections): a muted label, `count` as a muted badge
/// beside it while the section is collapsed, then any action and the
/// disclosure chevron.
pub(super) fn sidebar_disclosure_header(
    theme: &Theme,
    icon: Option<AnyElement>,
    label: SharedString,
    count: Option<usize>,
    action: Option<AnyElement>,
    chevron: AnyElement,
) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .h(px(SIDEBAR_DISCLOSURE_HEADER_HEIGHT))
        .px(px(Theme::SPACE_SM))
        .cursor_pointer()
        .children(icon)
        .child(super::sidebar_faded_label(
            "sidebar-disclosure-label".into(),
            false,
            div()
                .text_size(crate::typography::text_xs())
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted.opacity(0.5))
                .child(label),
        ))
        .children(count.map(|count| sidebar_count_badge(theme, count)))
        .child(div().flex_1())
        .children(action)
        .child(chevron)
}

/// The glyph leading a Devices heading: the cloud, a remote Linux server
/// (usually reached over SSH), or a computer.
fn sidebar_device_glyph(key: &str, state: &AppState) -> &'static str {
    if key == "cloud-computers" {
        return icons::CLOUD;
    }
    if state.local_device_id.as_deref() == Some(key) {
        return icons::MONITOR;
    }
    match state
        .devices
        .iter()
        .find(|device| device.id == key)
        .map(|device| device.platform.as_str())
    {
        Some("linux") => icons::REMOTE_SERVER,
        _ => icons::MONITOR,
    }
}

/// A project group's heading: the repository avatar and name read as a
/// list row (12px, near-foreground). On hover the disclosure chevron
/// follows the name and the row's actions (project settings, new chat)
/// appear at the right.
pub(super) fn sidebar_project_header(
    theme: &Theme,
    icon: Option<AnyElement>,
    label: SharedString,
    count: Option<usize>,
    actions: Vec<AnyElement>,
    chevron: AnyElement,
    group: SharedString,
) -> gpui::Div {
    // The avatar stays put; the chevron follows the name on hover. Without
    // an avatar the chevron leads instead, always visible.
    let (lead, trailing_chevron) = match icon {
        Some(icon) => (
            div()
                .size(px(SIDEBAR_PROJECT_AVATAR_SIZE))
                .flex_none()
                .child(icon),
            Some(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .opacity(0.0)
                    .group_hover(group.clone(), |style| style.opacity(1.0))
                    .child(chevron),
            ),
        ),
        None => (
            div()
                .size(px(SIDEBAR_PROJECT_AVATAR_SIZE))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(chevron),
            None,
        ),
    };
    div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .h(px(SIDEBAR_DISCLOSURE_HEADER_HEIGHT))
        .px(px(SIDEBAR_HEADER_PAD_X))
        .rounded(px(7.0))
        .cursor_pointer()
        .hover(|el| el.bg(theme.glass_hover()))
        .child(lead)
        .child(super::sidebar_faded_label(
            "sidebar-disclosure-label".into(),
            false,
            div()
                .text_size(crate::typography::text_xs())
                .text_color(theme.text)
                .child(label),
        ))
        .children(count.map(|count| sidebar_count_badge(theme, count)))
        .children(trailing_chevron)
        .child(div().flex_1())
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(1.0))
                .opacity(0.0)
                .group_hover(group, |style| style.opacity(1.0))
                .children(actions),
        )
}

/// An 18px hover action on a project heading (12px glyph).
fn sidebar_project_action(
    id: SharedString,
    glyph: &'static str,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .size(px(18.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_label(label)
        .hover(|el| el.bg(theme.glass_hover()))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .tip_above(label)
        .child(icon(glyph).size(px(12.0)).text_color(theme.text_muted))
}

/// Section header glyphs (chevron, `+`, `…`) share the label's muted tone.
pub(super) fn sidebar_header_glyph(theme: &Theme) -> gpui::Hsla {
    theme.text_muted.opacity(0.5)
}

pub(super) fn sidebar_section_heading(
    theme: &Theme,
    label: &'static str,
    id: &'static str,
) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(SIDEBAR_HEADING_GAP))
        // Every sidebar heading (Interns, and Projects, Threads or Devices)
        // shares one inset and size.
        .pl(px(Theme::SPACE_SM))
        .pr(px(Theme::SPACE_SM))
        .pt(px(10.))
        .pb(px(4.))
        .child(
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_1()
                .min_w_0()
                .text_size(crate::typography::text_sm())
                .line_height(crate::typography::ui_rems(16.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(label),
        )
}

/// The sidebar heading's icon buttons and the space between them.
const SIDEBAR_HEADER_BUTTON_SIZE: f32 = 22.0;
const SIDEBAR_HEADING_GAP: f32 = 2.0;
/// Rows in the project filter card, as tall as the view options card's.
const SPACES_MENU_ROW_HEIGHT: f32 = 30.0;

/// A 22px icon button in the sidebar's section heading (14px glyph).
pub(super) fn sidebar_header_button(
    id: &'static str,
    glyph: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    sidebar_header_button_tinted(id, glyph, theme.text_muted, theme)
}

/// [`sidebar_header_button`] with the glyph's resting tone.
pub(super) fn sidebar_header_button_tinted(
    id: &'static str,
    glyph: &'static str,
    color: gpui::Hsla,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover_text = theme.text;
    div()
        .id(id)
        .group("sidebar-header-button")
        .role(gpui::Role::Button)
        .tab_index(0)
        .size(px(SIDEBAR_HEADER_BUTTON_SIZE))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(|el| el.bg(theme.glass_hover()))
        .focus_visible(|el| el.border_1().border_color(theme.border_strong))
        .child(
            icon(glyph)
                .size(px(14.0))
                .text_color(color)
                .group_hover("sidebar-header-button", move |el| el.text_color(hover_text)),
        )
}

/// A collapsed section's session count, cut like the sidebar's pull-request
/// badge (16pt tall, 4pt radius, monospace digits) in a muted tone.
fn sidebar_count_badge(theme: &Theme, count: usize) -> gpui::Div {
    div()
        .flex_none()
        .h(px(16.0))
        .px(px(4.0))
        .flex()
        .items_center()
        .rounded(px(4.0))
        .bg(crate::theme::ink(0.06))
        .text_size(px(10.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .font_family(theme.font_mono.clone())
        .text_color(theme.text_muted.opacity(0.7))
        .child(SharedString::from(count.to_string()))
}

/// One activatable row of the open dropdown, in nav order. `AddSpace` names
/// the card's pinned "New project" footer, not a list row — keyboard nav
/// maps the list-length index to it.
#[derive(Clone, PartialEq)]
pub(super) enum SpacesMenuRow {
    All,
    Space(String),
    AddSpace,
}

/// New project navigates devices, locations, then folders on a command-palette surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProjectStep {
    Devices,
    Locations,
    Folders,
}

pub(super) struct NewFolderDraft {
    pub(super) input: Entity<ComposerInput>,
    busy: bool,
    pub(super) error: Option<SharedString>,
    focus_pending: bool,
    task: Option<Task<()>>,
    _events: Subscription,
}

pub(super) struct AddSpaceFlow {
    step: ProjectStep,
    location: Option<(String, Option<String>)>,
    /// The selected device.
    device: Option<Device>,
    /// The engine that device's folders and projects are on, when it is not
    /// this computer's.
    pub(super) owner: Option<Entity<AppState>>,
    /// Filter input; Enter descends into the highlighted folder. Carries the
    /// tab-completion ghost (the faint suffix ⇥ accepts), and a trailing `/`
    /// on a folder-naming query descends immediately.
    search: Entity<ComposerInput>,
    pub(super) browser: Loadable<FolderListing>,
    /// The selected device's mounted drives/volumes.
    /// Best-effort: an error just leaves the section at Home only.
    drives: Loadable<Vec<DriveEntry>>,
    /// Requested browser path (`None` = the device's default, i.e. home).
    browser_path: Option<String>,
    /// The device's home (the path a `None` browse resolved to) — breadcrumbs
    /// fold everything up to here into the Home crumb.
    home: Option<String>,
    /// Best-effort git seed for the CURRENT browser path (known when we
    /// descended through an entry whose `is_repo` we saw; the owning device's
    /// SpacesSync re-verifies either way).
    browser_repo: bool,
    /// Keyboard highlight within the current step’s filtered rows.
    active: usize,
    submit_busy: bool,
    error: Option<SharedString>,
    /// Inline "New folder" form active in the current directory.
    pub(super) new_folder: Option<NewFolderDraft>,
    /// Tracked on the card (`track_focus`) — puts the card on the keyboard
    /// dispatch path so ↑↓/⌫/esc reach `add_space_key` while the search input
    /// holds focus (the structure every working picker uses).
    focus: FocusHandle,
    /// Folder-list scroll — keyboard navigation keeps the highlighted row in
    /// view (`scroll_to_item`).
    list_scroll: gpui::ScrollHandle,
    /// Horizontal breadcrumb strip; `crumb_key` is the path it last revealed.
    crumb_scroll: gpui::ScrollHandle,
    crumb_key: String,
    focus_pending: bool,
    load_task: Option<Task<()>>,
    drives_task: Option<Task<()>>,
    submit_task: Option<Task<()>>,
    /// Folders matching the query anywhere under the device's home (Home
    /// location only).
    home_search: HomeFolderSearch,
    _search_events: Subscription,
}

/// Shorter queries match nearly every folder under home; they are not sent.
const HOME_FOLDER_MIN_QUERY_CHARS: usize = 2;
const HOME_FOLDER_RESULTS: u16 = 20;
const HOME_FOLDER_INDEX_RETRY: Duration = Duration::from_millis(500);
const HOME_FOLDER_INDEX_RETRY_MAX: Duration = Duration::from_secs(2);

/// The new-project picker's search over the device's home, answered by the
/// host's home search index (the one projectless chats use). Entering Home
/// starts the index; leaving Home or closing the picker releases it unless a
/// projectless chat warmed it.
#[derive(Default)]
struct HomeFolderSearch {
    /// Bumped per request; an answer to an older one is dropped.
    generation: u64,
    loading: bool,
    /// The host's index was still scanning at the last answer.
    indexing: bool,
    results: Vec<HomeFolderMatch>,
    /// A request reached the host, so it may hold an index to release.
    started: bool,
    /// The host predates `SearchHomeFolders`; the section stays hidden.
    unsupported: bool,
    task: Option<Task<()>>,
    /// The request that started the host's index.
    warm_task: Option<Task<()>>,
}

/// Refresh `SearchHomeFolders` until indexing finishes, backing off between
/// replies. `generation` identifies the query; `None` is a one-shot warm-up
/// whose answer only tells whether the host supports the method.
fn request_home_folders(
    engine: crate::state::EngineHandle,
    device_id: Option<String>,
    local: Option<String>,
    query: String,
    generation: Option<u64>,
    cx: &mut Context<Shell>,
) -> Task<()> {
    let request = SearchHomeFoldersRequest {
        query,
        limit: Some(HOME_FOLDER_RESULTS),
    };
    cx.spawn(async move |this, cx| {
        let mut params = match serde_json::to_value(&request) {
            Ok(serde_json::Value::Object(params)) => params,
            _ => return,
        };
        add_space_target(&mut params, device_id.as_deref(), local.as_deref());
        let params = serde_json::Value::Object(params);
        let mut delay = HOME_FOLDER_INDEX_RETRY;
        loop {
            let result = engine
                .client()
                .call(methods::SEARCH_HOME_FOLDERS, params.clone())
                .await;
            let retry = this
                .update(cx, |shell, cx| {
                    let selected = shell
                        .add_space
                        .as_ref()
                        .and_then(|flow| shell.add_space_folder_rows(cx).get(flow.active).cloned());
                    let Some(search) = shell.add_space.as_mut().map(|flow| &mut flow.home_search)
                    else {
                        return false;
                    };
                    if generation.is_some() && generation != Some(search.generation) {
                        return false;
                    }
                    if let Err(zuse_rpc::RpcError::UnknownMethod(_)) = &result {
                        search.unsupported = true;
                        search.started = false;
                        search.loading = false;
                        search.indexing = false;
                        cx.notify();
                        return false;
                    }
                    if generation.is_none() || search.unsupported {
                        return false;
                    }
                    search.loading = false;
                    search.indexing = false;
                    match result.map(serde_json::from_value::<HomeFolderSearchResult>) {
                        Ok(Ok(found)) => {
                            search.indexing = found.indexing;
                            search.results = found.matches;
                        }
                        Ok(Err(error)) => {
                            tracing::debug!(%error, "home folder search answer did not decode");
                        }
                        Err(error) => tracing::debug!(%error, "home folder search failed"),
                    }
                    let retry = search.indexing;
                    // New partial results may reorder the rows under the cursor.
                    if let Some(selected) = selected
                        && let Some(active) = shell
                            .add_space_folder_rows(cx)
                            .iter()
                            .position(|row| row == &selected)
                        && let Some(flow) = shell.add_space.as_mut()
                    {
                        flow.active = active;
                    }
                    cx.notify();
                    retry
                })
                .unwrap_or(false);
            if !retry {
                break;
            }
            // The stored task is dropped on edits, navigation or close. Wait
            // after the reply so slow hosts never accumulate parallel calls.
            cx.background_executor().timer(delay).await;
            delay = (delay * 2).min(HOME_FOLDER_INDEX_RETRY_MAX);
            let current = this
                .update(cx, |shell, _| {
                    shell.add_space_in_home()
                        && shell.add_space.as_ref().is_some_and(|flow| {
                            generation == Some(flow.home_search.generation)
                                && !flow.home_search.unsupported
                        })
                })
                .unwrap_or(false);
            if !current {
                break;
            }
        }
    })
}

/// One row of the Folders step, in navigation order.
#[derive(Clone, Debug, PartialEq)]
enum FolderRow {
    /// A subfolder of the open folder, matched by name.
    Local(zuse_protocol::FolderEntry),
    /// A folder anywhere under home.
    Home(HomeFolderMatch),
}

/// `targetDeviceId` for a remote device; local calls skip the relay.
fn add_space_target(
    params: &mut serde_json::Map<String, serde_json::Value>,
    device_id: Option<&str>,
    local: Option<&str>,
) {
    if let Some(target) = device_id
        && local != Some(target)
    {
        params.insert(
            "targetDeviceId".into(),
            serde_json::Value::String(target.to_owned()),
        );
    }
}

/// The title over the picker's matches from under home, with the host's
/// search status trailing.
fn home_folders_header(theme: &Theme, status: Option<&'static str>) -> gpui::Div {
    div()
        .px(px(8.0))
        .pt(px(2.0))
        .pb(px(4.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(crate::typography::text_xs())
        .text_color(theme.text_muted)
        .child(crate::localization::element(
            zuse_i18n::messages::native::in_home,
        ))
        .when_some(status, |header, status| {
            header.child(div().opacity(0.7).child(status))
        })
}

/// A folder from under home: its name (query highlighted), then where it
/// lives (`~/…`), marked when it is a repository.
fn home_folder_row(
    row: gpui::Stateful<gpui::Div>,
    found: &HomeFolderMatch,
    query: &str,
    theme: &Theme,
    cx: &Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    let (name, parent) = match found.relative.rsplit_once('/') {
        Some((parent, name)) => (name, format!("~/{parent}")),
        None => (found.relative.as_str(), "~".to_owned()),
    };
    let (path, is_repo) = (found.path.clone(), found.is_repo);
    row.aria_label(SharedString::from(format!("{name} in {parent}")))
        .child(
            icon(icons::FOLDER)
                .size(px(16.0))
                .flex_none()
                .text_color(theme.text_muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .overflow_hidden()
                .child(div().flex_none().child(popover::search_highlight(
                    SharedString::from(name.to_owned()),
                    Some(query),
                    theme,
                )))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text_muted)
                        .child(SharedString::from(parent)),
                ),
        )
        .when(is_repo, |el| {
            el.child(
                icon(icons::GIT_STATE_BRANCH)
                    .size(px(12.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
        })
        .on_click(
            cx.listener(move |this, _, _, cx| this.add_space_descend(path.clone(), is_repo, cx)),
        )
}

/// Folder crumbs shown before the middle folds into `…`, and how many of the
/// deepest stay visible once it does.
const CRUMB_FOLDERS_MAX: usize = 3;
const CRUMB_FOLDERS_TAIL: usize = 2;

/// Fold the middle of a deep trail: returns the folders hidden behind `…`,
/// leaving the deepest [`CRUMB_FOLDERS_TAIL`] in `folders`.
fn fold_crumb_folders<T>(folders: &mut Vec<T>) -> Vec<T> {
    if folders.len() <= CRUMB_FOLDERS_MAX {
        return Vec::new();
    }
    folders
        .drain(..folders.len() - CRUMB_FOLDERS_TAIL)
        .collect()
}

struct Crumb {
    name: SharedString,
    glyph: Option<&'static str>,
    current: bool,
    target: CrumbTarget,
}

enum CrumbTarget {
    Devices,
    Locations,
    Location(String, Option<String>),
    Folder(String),
    /// The `…` fold; opens [`Shell::render_project_crumb_menu`].
    More,
}

pub(super) fn device_glyph(platform: &str) -> &'static str {
    match platform {
        "macos" | "darwin" => icons::LAPTOP,
        "web" => icons::GLOBAL,
        "ios" | "android" => icons::SMARTPHONE,
        _ => icons::MONITOR,
    }
}

/// Segment-aware "is `path` at or under `base`" (`/media/a` is not under
/// `/media/ab`); a root base covers everything. Either separator counts, so
/// Windows drive paths (`D:\` under `D:\`) work too.
fn path_under(path: &str, base: &str) -> bool {
    let path = folder_path_key(path);
    let base = folder_path_key(base);
    let base = base.trim_end_matches(['/', '\\']);
    base.is_empty()
        || path
            .strip_prefix(base)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
}

/// The space-row Rename dialog (same shape as [`RenameChatDialog`]).
pub(super) struct RenameSpaceDialog {
    /// The key of the computer the project is on.
    pub computer: String,
    pub space_id: String,
    pub input: Entity<ComposerInput>,
    pub focus_pending: bool,
    pub _events: Subscription,
}

/// Dot color for a chat's display status (tab dots + Sessions rows).
pub(crate) fn status_dot_color(status: ChatIndicator, theme: &Theme) -> gpui::Hsla {
    match status {
        // Preset activity tone, not warning amber: running is routine.
        // Non-done statuses sit well below full
        // strength: at full alpha the colored words shouted across the
        // whole sidebar (user request) — only Done keeps its pop.
        ChatIndicator::Working => theme.busy.opacity(0.55),
        // Blue: "asking you a question" must read differently from "busy
        // working" at a glance.
        ChatIndicator::AwaitingInput => theme.accent.opacity(0.6),
        ChatIndicator::Errored => theme.danger.opacity(0.65),
        // Green: finished-but-unseen reads as "ready for you".
        ChatIndicator::Completed => {
            theme.success.opacity(0.9) // emerald-400
        }
        ChatIndicator::Idle => crate::theme::ink(0.14),
    }
}

/// The mark for a chat that needs attention, each reason with its own shape;
/// routine states (working, done, idle) have none.
pub(crate) fn status_glyph(
    status: ChatIndicator,
    queued: bool,
    undelivered: bool,
    awaiting: Option<zuse_protocol::AwaitingInputKind>,
    theme: &Theme,
) -> Option<(&'static str, gpui::Hsla)> {
    use zuse_protocol::AwaitingInputKind as Kind;
    if undelivered {
        return Some((icons::STATUS_FAILED, theme.danger.opacity(0.8)));
    }
    if queued {
        return Some((icons::STATUS_QUEUED, theme.text_muted));
    }
    match status {
        ChatIndicator::Errored => Some((icons::STATUS_FAILED, theme.danger.opacity(0.8))),
        ChatIndicator::AwaitingInput => Some(match awaiting {
            Some(Kind::Plan) => (icons::STATUS_PLAN, theme.success),
            Some(Kind::Permission) => (icons::STATUS_PERMISSION, theme.warning),
            Some(Kind::Question) | None => (icons::STATUS_QUESTION, theme.warning),
        }),
        _ => None,
    }
}

// Handle-based rail host for the spaces dropdown: its list is a plain
// tracked scroller, so the trait's default metrics/press/drag (off the live
// ScrollHandle) apply unchanged.
impl popover::ScrollRailHost for Shell {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        &mut self.spaces_menu_bar
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.spaces_menu.get().map(|menu| menu.list_scroll.clone())
    }
}

impl Shell {
    pub(super) fn begin_sidebar_disclosure_motion(
        &mut self,
        key: &str,
        resting_height: f32,
        target_height: f32,
    ) {
        let previous = self.sidebar_disclosure_motion.get(key).copied();
        let from = previous
            .filter(|motion| motion.animating())
            .map(SidebarDisclosureMotion::current)
            .unwrap_or(resting_height);
        let epoch = previous.map_or(1, |motion| motion.epoch + 1);
        self.sidebar_disclosure_motion.insert(
            key.to_owned(),
            SidebarDisclosureMotion::new(epoch, from, target_height),
        );
    }

    pub(super) fn render_sidebar_disclosure_body(
        &self,
        key: &str,
        open: bool,
        full_height: f32,
        content: AnyElement,
    ) -> AnyElement {
        let target = if open { full_height } else { 0.0 };
        let frame = div().w_full().flex_none().overflow_hidden().child(content);
        let Some(tween) = self
            .sidebar_disclosure_motion
            .get(key)
            .copied()
            .filter(|motion| motion.animating())
        else {
            return frame.h(px(target)).into_any_element();
        };
        let denominator = full_height.max(1.0);
        frame
            .with_animation(
                SharedString::from(format!("sidebar-disclosure-{key}-{}", tween.epoch)),
                motion::COLLAPSE.animation(),
                move |el, t| {
                    let height = motion::lerp(tween.from, tween.to, t);
                    let reveal = (height / denominator).clamp(0.0, 1.0);
                    el.h(px(height))
                        .opacity(0.35 + 0.65 * reveal)
                        .relative()
                        .top(px(-3.0 * (1.0 - reveal)))
                },
            )
            .into_any_element()
    }

    pub(super) fn sidebar_disclosure_chevron(
        &self,
        key: &str,
        open: bool,
        theme: &Theme,
    ) -> AnyElement {
        let resting_reveal = if open { 1.0 } else { 0.0 };
        let chevron = icon(icons::ALT_ARROW_RIGHT)
            .size(px(12.0))
            .text_color(sidebar_header_glyph(theme));
        if let Some(tween) = self
            .sidebar_disclosure_motion
            .get(key)
            .copied()
            .filter(|motion| motion.animating())
        {
            let denominator = tween.from.max(tween.to).max(1.0);
            let from = (tween.from / denominator).clamp(0.0, 1.0);
            let to = (tween.to / denominator).clamp(0.0, 1.0);
            div()
                .flex_none()
                .size(px(12.0))
                .child(chevron.with_animation(
                    SharedString::from(format!("sidebar-chevron-{key}-{}", tween.epoch)),
                    motion::COLLAPSE.animation(),
                    move |el, t| {
                        let reveal = motion::lerp(from, to, t);
                        el.with_transformation(gpui::Transformation::rotate(gpui::percentage(
                            reveal * 0.25,
                        )))
                    },
                ))
                .into_any_element()
        } else {
            div()
                .flex_none()
                .size(px(12.0))
                .child(
                    chevron.with_transformation(gpui::Transformation::rotate(gpui::percentage(
                        resting_reveal * 0.25,
                    ))),
                )
                .into_any_element()
        }
    }
    // ---- space filter ----

    /// Set the sidebar's session filter (`None` = All spaces). On the
    /// new-session canvas the space context follows the filter — the canvas
    /// default is "the space you're looking at".
    pub(super) fn set_space_filter(&mut self, filter: Option<String>, cx: &mut Context<Self>) {
        if self.settings.space_filter != filter {
            self.activity_settled_limit = 10;
            self.cancel_pinned_session_drag(cx);
        }
        self.settings.space_filter = filter.clone();
        self.close_spaces_menu(cx);
        self.schedule_save(cx);
        {
            self.apply_canvas_project_filter(cx);
        }
        if let Some(page) = self.pull_requests_page.as_ref() {
            page.update(cx, |page, cx| page.on_project_scope_changed(cx));
        }
        cx.notify();
    }

    fn apply_canvas_project_filter(&mut self, cx: &mut Context<Self>) {
        if !self.canvas_in_front(cx) {
            return;
        }
        let Some(filter) = self.settings.space_filter.clone() else {
            return;
        };
        if self.sidebar_filter_space(&filter, cx).is_none() {
            return;
        }
        // The canvas in front is on the computer in front.
        let front = self.front_source(cx);
        front.update(cx, |state, _| state.no_project = false);
        let on = self.row_computer(&self.front_key(cx), cx);
        if let Some(id) = on.and_then(|on| self.computer_project_filter(&on, Some(&filter), cx))
            && front.read(cx).space_row(&id).is_some()
        {
            front.update(cx, |state, cx| state.select_space(Some(id), cx));
        } else {
            self.route_filtered_canvas(cx);
        }
    }

    /// Close the space-filter dropdown through the exit animation (no-op when
    /// it isn't open). Every close path funnels here so the menu always
    /// animates out instead of vanishing.
    pub(super) fn close_spaces_menu(&mut self, cx: &mut Context<Self>) {
        if self.spaces_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.spaces_menu);
            cx.notify();
        }
    }

    fn on_spaces_menu_list_hover(
        &mut self,
        hovered: &bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.spaces_menu_bar.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    /// Open the new-session canvas in a just-added space, preserving the
    /// sidebar's current project filter.
    pub(super) fn land_in_owned_space(
        &mut self,
        owner: &Entity<AppState>,
        space_id: String,
        cx: &mut Context<Self>,
    ) {
        // A project added from an Intern form stays on the form, which adopts it.
        if matches!(self.route, Route::Intern) {
            cx.notify();
            return;
        }
        let Some(key) = self
            .computers
            .iter()
            .find(|computer| &computer.client == owner)
            .map(|computer| computer.key.clone())
        else {
            return;
        };
        if !self.front_computer(&key, cx) {
            return;
        }
        self.cancel_pinned_session_drag(cx);
        self.set_route(Route::Chat, cx);
        self.focus_composer(cx);
        // "All" stays as-is; an explicit project filter follows the new
        // project so the first send lands in a visible session.
        if self.settings.space_filter.is_some() {
            self.settings.space_filter = owner
                .read(cx)
                .space_row(&space_id)
                .map(remote_workspaces::project_filter_id);
        }
        if owner == &self.state {
            self.settings.last_space_id = Some(space_id.clone());
        }
        // The canvas first: leaving a chat puts its own target back, which
        // the new project then replaces.
        self.show_front(super::front_conversation::Front::Canvas, cx);
        // Adding a checkout is an explicit computer pick, even if the
        // canvas was previously targeting a Cloud repository.
        let pickers = self.chat(cx).composer().read(cx).pickers().clone();
        pickers.update(cx, |p, cx| p.apply_canvas_project(Some(space_id), None, cx));
        self.schedule_save(cx);
        cx.notify();
    }

    // ---- sidebar sections ----

    pub(super) fn sidebar_transfer_extra_gap(&self, group: &str) -> f32 {
        self.sidebar_session_transfer
            .as_ref()
            .or_else(|| {
                self.sidebar_session_return
                    .as_ref()
                    .map(|state| &state.transfer)
            })
            .and_then(|drag| drag.section_gaps.get(group))
            .map_or(0.0, |gap| {
                if self.reduced_motion {
                    gap.to
                } else {
                    gap.current()
                }
            })
    }

    fn render_sidebar_gap_row(
        &mut self,
        row: AnyElement,
        id: &str,
        group: &str,
        index: usize,
    ) -> AnyElement {
        let returning = self.sidebar_session_transfer.is_none();
        let transfer = if let Some(drag) = self.sidebar_session_transfer.as_mut() {
            Some(drag)
        } else {
            self.sidebar_session_return
                .as_mut()
                .map(|returning| &mut returning.transfer)
        };
        let Some(drag) = transfer else {
            return row;
        };
        // Pin-to-pin keeps the existing sibling-slide implementation.
        let target = if returning || (group == "pinned" && drag.source_group == "pinned") {
            0.0
        } else {
            drag.preview
                .as_ref()
                .filter(|gap| gap.group == group)
                .map_or(0.0, |gap| {
                    sidebar_gap_offset(
                        index,
                        (drag.source_group == group).then_some(drag.source_index),
                        gap.index,
                        drag.row_height + SIDEBAR_LIST_GAP,
                    )
                })
        };
        let slide = drag
            .siblings
            .entry(id.to_owned())
            .or_insert_with(|| SidebarSessionSlide {
                from: 0.0,
                to: 0.0,
                epoch: drag.slide.epoch,
                started: std::time::Instant::now(),
            });
        slide.retarget(target);
        let (from, to, epoch) = (slide.from, slide.to, slide.epoch);
        let frame = div().relative().child(row);
        if !returning || self.reduced_motion {
            frame.top(px(to)).into_any_element()
        } else {
            frame
                .with_animation(
                    SharedString::from(format!("session-gap-{id}-{epoch}")),
                    TAB_SLIDE.animation(),
                    move |el, t| el.top(px(motion::lerp(from, to, t))),
                )
                .into_any_element()
        }
    }

    pub(super) fn begin_sidebar_session_transfer(
        &mut self,
        payload: &SidebarSessionDrag,
        cursor_offset: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.chat_status_hover = None;
        self.cancel_pinned_session_drag(cx);
        self.sidebar_session_return = None;
        self.pinned_session_drag_generation = self.pinned_session_drag_generation.wrapping_add(1);
        let lifted = window.mouse_position() - cursor_offset;
        self.sidebar_session_transfer = Some(SidebarSessionTransfer {
            payload: payload.clone(),
            origin: std::rc::Rc::new(std::cell::Cell::new(
                window.mouse_position() - cursor_offset,
            )),
            cursor_offset,
            pointer: window.mouse_position(),
            viewport: None,
            preview: None,
            source_group: String::new(),
            source_index: 0,
            row_height: 0.0,
            source_collapse: SidebarSessionSlide {
                from: 0.0,
                to: 0.0,
                epoch: 0,
                started: std::time::Instant::now(),
            },
            collapsed_height: 0.0,
            section_gaps: Default::default(),
            siblings: Default::default(),
            slide: SidebarSessionSlide {
                from: f32::from(lifted.y),
                to: f32::from(lifted.y),
                epoch: self.pinned_session_drag_generation << 32,
                started: std::time::Instant::now(),
            },
            slide_x: SidebarSessionSlide {
                from: f32::from(lifted.x),
                to: f32::from(lifted.x),
                epoch: self.pinned_session_drag_generation << 32,
                started: std::time::Instant::now(),
            },
        });
        {
            let origin = self
                .sidebar_session_transfer
                .as_ref()
                .unwrap()
                .origin
                .clone();
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(
                            SIDEBAR_DRAG_SCROLL_FRAME_MS,
                        ))
                        .await;
                    let keep_running = this
                        .update(cx, |shell, cx| {
                            let Some(transfer) = shell.sidebar_session_transfer.as_ref() else {
                                return false;
                            };
                            if !cx.has_active_drag()
                                || !std::rc::Rc::ptr_eq(&origin, &transfer.origin)
                            {
                                return false;
                            }
                            // Layout also animates while the pointer is stationary.
                            cx.notify();
                            // Pinned drags already have their own edge-scroll loop.
                            if transfer
                                .payload
                                .visible_ids
                                .contains(&transfer.payload.chat_id)
                            {
                                return true;
                            }
                            let Some(viewport) = transfer.viewport else {
                                return true;
                            };
                            if !viewport.contains(&transfer.pointer) {
                                return true;
                            }
                            let delta = pinned_drag_scroll_delta(
                                f32::from(transfer.pointer.y),
                                f32::from(viewport.top()),
                                f32::from(viewport.bottom()),
                            );
                            let offset = shell.sidebar_scroll.offset();
                            let scroll_top = -f32::from(offset.y);
                            let max_scroll = f32::from(shell.sidebar_scroll.max_offset().y);
                            let next = (scroll_top + delta).clamp(0.0, max_scroll);
                            if next != scroll_top {
                                shell
                                    .sidebar_scroll
                                    .set_offset(gpui::point(offset.x, px(-next)));
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !keep_running {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn sidebar_session_transfer_is_valid(
        &self,
        payload: &SidebarSessionDrag,
        cx: &App,
    ) -> bool {
        let Some(on) = &self.row_computer(&payload.computer, cx) else {
            return false;
        };
        if payload.filter != self.settings.space_filter
            || self.active_sidebar_pin_profile_key(on, cx).as_deref() != Some(&payload.profile_key)
        {
            return false;
        }
        let state = on.source.read(cx);
        let visible: HashSet<String> = self
            .computer_sidebar_chats(on, state, Utc::now(), payload.filter.as_deref(), cx)
            .into_iter()
            .map(|(_, chat)| chat.id.clone())
            .collect();
        if !visible.contains(&payload.chat_id) {
            return false;
        }
        let pins = self.sidebar_pins_for_profile(on, &payload.profile_key, cx);
        let current: Vec<_> = pins.into_iter().filter(|id| visible.contains(id)).collect();
        current == *payload.visible_ids
    }

    pub(super) fn cancel_sidebar_session_transfer(&mut self, cx: &mut Context<Self>) {
        self.chat_status_hover = None;
        self.cancel_pinned_session_drag(cx);
        if let Some(mut transfer) = self.sidebar_session_transfer.take() {
            transfer.preview = None;
            if !self.reduced_motion && self.sidebar_session_transfer_is_valid(&transfer.payload, cx)
            {
                self.sidebar_session_return = Some(SidebarSessionReturn {
                    transfer,
                    epoch: self.pinned_session_drag_generation,
                    started: std::time::Instant::now(),
                });
                let epoch = self.pinned_session_drag_generation;
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(
                                SIDEBAR_DRAG_SCROLL_FRAME_MS,
                            ))
                            .await;
                        let keep_running = this
                            .update(cx, |shell, cx| {
                                let Some(returning) = shell.sidebar_session_return.as_ref() else {
                                    return false;
                                };
                                if returning.epoch != epoch {
                                    return false;
                                }
                                if returning.started.elapsed() >= TAB_SLIDE.total()
                                    && returning.transfer.slide.started.elapsed()
                                        >= TAB_SLIDE.total()
                                    && returning.transfer.source_collapse.started.elapsed()
                                        >= TAB_SLIDE.total()
                                    && returning
                                        .transfer
                                        .section_gaps
                                        .values()
                                        .all(|gap| gap.started.elapsed() >= TAB_SLIDE.total())
                                {
                                    shell.sidebar_session_return = None;
                                    cx.notify();
                                    return false;
                                }
                                cx.notify();
                                true
                            })
                            .unwrap_or(false);
                        if !keep_running {
                            break;
                        }
                    }
                })
                .detach();
                self.pinned_session_drag_generation =
                    self.pinned_session_drag_generation.wrapping_add(1);
            }
            cx.notify();
        }
    }

    pub(super) fn render_moving_sidebar_session(
        &mut self,
        row: AnyElement,
        height: f32,
        theme: &Theme,
    ) -> AnyElement {
        // Window coordinates: the row is drawn deferred and anchored, above
        // everything and outside the sidebar's clip, so it can be carried out
        // of the sidebar (onto a composer, to mention it). Elements live for
        // one frame, so it is built here, never stashed for another view.
        let list = self.sidebar_scroll.bounds();
        let width = (f32::from(list.size.width) - 2.0 * Theme::SPACE_SM).max(0.0);
        let returning = self.sidebar_session_transfer.is_none();
        let transfer = if let Some(transfer) = self.sidebar_session_transfer.as_mut() {
            transfer
        } else {
            &mut self.sidebar_session_return.as_mut().unwrap().transfer
        };
        let origin = transfer.origin.get();
        let (target_x, target_y) = if returning {
            (f32::from(origin.x), f32::from(origin.y))
        } else {
            let lifted = transfer.pointer - transfer.cursor_offset;
            // Over the sidebar it keeps its column for reordering; anywhere
            // else it follows the pointer.
            let x = if transfer.pointer.x <= list.right() {
                origin.x
            } else {
                lifted.x
            };
            (f32::from(x), f32::from(lifted.y))
        };
        for (slide, target) in [
            (&mut transfer.slide, target_y),
            (&mut transfer.slide_x, target_x),
        ] {
            if returning {
                slide.retarget(target);
            } else {
                slide.from = target;
                slide.to = target;
                slide.started = std::time::Instant::now();
            }
        }
        let (from, to) = (transfer.slide.from, transfer.slide.to);
        let (from_x, to_x) = (transfer.slide_x.from, transfer.slide_x.to);
        let epoch = transfer.slide.epoch ^ transfer.slide_x.epoch.rotate_left(16);
        // Lifted, the row is frosted glass a level above the sidebar (the
        // queue's dragged row): what slides beneath reads as blurred, not
        // through its text. Returning to its slot it settles back unlifted.
        let row = if returning {
            row
        } else {
            crate::frost::frosted(
                8.0,
                crate::frost::MENU_BLUR,
                div()
                    .size_full()
                    .rounded(px(8.0))
                    .bg(crate::popover::surface_bg(theme))
                    .shadow_md()
                    .child(
                        div()
                            .size_full()
                            .rounded(px(8.0))
                            .bg(crate::theme::wash(0.06))
                            .child(row),
                    ),
            )
            .into_any_element()
        };
        let frame = div()
            .debug_selector(|| "sidebar-lifted-session".into())
            .relative()
            .w(px(width))
            .h(px(height))
            .rounded(px(8.0))
            .child(row);
        // Anchored at the destination; a slide home eases its offset to zero.
        let frame = if self.reduced_motion {
            frame.into_any_element()
        } else {
            frame
                .with_animation(
                    ("sidebar-session-slide", epoch),
                    TAB_SLIDE.animation(),
                    move |el, t| {
                        el.left(px(motion::lerp(from_x - to_x, 0.0, t)))
                            .top(px(motion::lerp(from - to, 0.0, t)))
                    },
                )
                .into_any_element()
        };
        gpui::deferred(
            gpui::anchored()
                .position(gpui::point(px(to_x), px(to)))
                .child(frame),
        )
        .with_priority(1)
        .into_any_element()
    }

    pub(super) fn finish_sidebar_session_transfer(
        &mut self,
        on: &RowComputer,
        payload: &SidebarSessionDrag,
        target: SidebarSessionDrop,
        cx: &mut Context<Self>,
    ) {
        self.chat_status_hover = None;
        // A row only moves within its own computer's list.
        let matches_drag = payload.computer == on.key
            && self.sidebar_session_transfer.as_ref().is_some_and(|drag| {
                drag.payload.chat_id == payload.chat_id
                    && drag.payload.profile_key == payload.profile_key
                    && drag.payload.filter == payload.filter
                    && drag.payload.visible_ids == payload.visible_ids
            });
        if !matches_drag || !self.sidebar_session_transfer_is_valid(payload, cx) {
            self.cancel_sidebar_session_transfer(cx);
            return;
        }
        if let SidebarSessionDrop::Section(id) = &target {
            if !self
                .active_sidebar_sections(on, cx)
                .iter()
                .any(|section| &section.id == id)
            {
                self.cancel_sidebar_session_transfer(cx);
                return;
            }
        }
        let saved = self.raw_sidebar_pins(on, cx);
        let next = sidebar_session_drop_pins(
            &saved,
            &payload.visible_ids,
            &payload.chat_id,
            target.clone(),
        );
        let sections = self.active_sidebar_sections(on, cx);
        let source_section = sections
            .iter()
            .find(|section| section.session_ids.contains(&payload.chat_id))
            .map(|section| section.id.as_str());
        let target_section = match &target {
            SidebarSessionDrop::Section(id) => Some(id.as_str()),
            _ => None,
        };
        // Sections keep a placed order, as Pinned does: where the drop lands
        // among the section's members.
        let (after, before, reordered) = match target_section {
            Some(id) => self.sidebar_section_drop_anchors(on, id, &payload.chat_id, cx),
            None => (None, None, false),
        };
        if saved == next && source_section == target_section && !reordered {
            // A no-op drop still animates home; ordinary groups retain recency order.
            self.cancel_sidebar_session_transfer(cx);
            return;
        }
        // Validate and accept before ending the preview. Rejected drops use
        // the same animated return path as dropping outside a destination.
        let change = if let Some(index) = next.iter().position(|id| id == &payload.chat_id) {
            let after = index.checked_sub(1).and_then(|i| next.get(i)).cloned();
            let before = next.get(index + 1).cloned();
            if saved.contains(&payload.chat_id) {
                zuse_protocol::SidebarPinChange::Move {
                    session_id: payload.chat_id.clone(),
                    after,
                    before,
                }
            } else {
                zuse_protocol::SidebarPinChange::Pin {
                    session_id: payload.chat_id.clone(),
                    after,
                    before,
                }
            }
        } else {
            zuse_protocol::SidebarPinChange::Unpin {
                session_id: payload.chat_id.clone(),
            }
        };
        if on.source.read(cx).workspace_scope != Some(WorkspaceScope::Local)
            && !matches!(target, SidebarSessionDrop::Pinned(_))
        {
            if !self.change_sidebar_section(
                on,
                zuse_protocol::SidebarSectionChange::Assign {
                    session_id: payload.chat_id.clone(),
                    section_id: target_section.map(str::to_owned),
                    after: after.clone(),
                    before: before.clone(),
                },
                cx,
            ) {
                self.cancel_sidebar_session_transfer(cx);
                return;
            }
        } else {
            if saved != next
                && !self.apply_sidebar_pin_change(on, payload.profile_key.clone(), change, cx)
            {
                self.cancel_sidebar_session_transfer(cx);
                return;
            }
            if !matches!(target, SidebarSessionDrop::Pinned(_))
                || on.source.read(cx).workspace_scope == Some(WorkspaceScope::Local)
                || saved == next
            {
                self.change_sidebar_section(
                    on,
                    zuse_protocol::SidebarSectionChange::Assign {
                        session_id: payload.chat_id.clone(),
                        section_id: target_section.map(str::to_owned),
                        after,
                        before,
                    },
                    cx,
                );
            }
        }
        self.sidebar_session_transfer = None;
        self.cancel_pinned_session_drag(cx);
        if matches!(target, SidebarSessionDrop::Pinned(_)) {
            self.pinned_open = true;
        }
        // Membership changes preserve each group's live activity sort.
        // Drag previews already animated this move. Establish a fresh layout
        // baseline so the automatic resort glide does not replay it on release.
        self.clear_sidebar_resort(&on.key);
        cx.notify();
    }

    /// Where a drop into section `id` places `chat`: its left and right
    /// neighbours among the section's members, and whether that moves it.
    /// The preview gap names the slot among the rows on screen; a collapsed
    /// section, or a drop without a gap, appends.
    fn sidebar_section_drop_anchors(
        &self,
        on: &RowComputer,
        id: &str,
        chat: &str,
        cx: &Context<Self>,
    ) -> (Option<String>, Option<String>, bool) {
        let Some(section) = self
            .active_sidebar_sections(on, cx)
            .into_iter()
            .find(|section| section.id == id)
        else {
            return (None, None, false);
        };
        let others: Vec<String> = section
            .session_ids
            .iter()
            .filter(|member| *member != chat)
            .cloned()
            .collect();
        let group = format!("regular:section:{id}");
        let gap = self
            .sidebar_session_transfer
            .as_ref()
            .and_then(|drag| drag.preview.as_ref())
            .filter(|gap| gap.group == group && !section.collapsed);
        let (after, before) = match gap {
            Some(gap) => {
                let model = self.sidebar_listing(on, None, cx).model;
                let shown: Vec<String> = model
                    .section(id)
                    .map(|section| {
                        section
                            .rows
                            .iter()
                            .filter_map(|row| row.id.chat().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let shown: Vec<&String> = shown.iter().collect();
                let mut index = gap.index;
                if let Some(source) = shown.iter().position(|member| *member == chat)
                    && index > source
                {
                    index -= 1;
                }
                let shown: Vec<&String> = shown.into_iter().filter(|m| *m != chat).collect();
                let after = index
                    .checked_sub(1)
                    .and_then(|i| shown.get(i))
                    .map(|m| (*m).clone());
                let before = shown.get(index).map(|m| (*m).clone());
                if after.is_none() && before.is_none() {
                    (others.last().cloned(), None)
                } else {
                    (after, before)
                }
            }
            None => (others.last().cloned(), None),
        };
        let mut placed = others;
        let index = zuse_protocol::section_insert_index(&placed, &after, &before);
        placed.insert(index, chat.to_owned());
        (after, before, placed != section.session_ids)
    }

    pub(super) fn update_pinned_session_drag(
        &mut self,
        payload: &SidebarSessionDrag,
        over: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(on) = self.row_computer(&payload.computer, cx) else {
            self.cancel_pinned_session_drag(cx);
            return;
        };
        if !self.pinned_open
            || self.active_sidebar_pin_profile_key(&on, cx).as_deref() != Some(&payload.profile_key)
        {
            self.cancel_pinned_session_drag(cx);
            return;
        }
        let Some(from) = payload
            .visible_ids
            .iter()
            .position(|id| id == &payload.chat_id)
        else {
            self.cancel_pinned_session_drag(cx);
            return;
        };
        if over >= payload.visible_ids.len() {
            self.cancel_pinned_session_drag(cx);
            return;
        }
        match &mut self.pinned_session_drag {
            Some(drag)
                if drag.chat_id == payload.chat_id
                    && drag.computer == payload.computer
                    && drag.filter == payload.filter
                    && drag.profile_key == payload.profile_key
                    && drag.visible_ids.as_ref() == payload.visible_ids.as_ref()
                    && drag.over != over =>
            {
                drag.prev_over = drag.over;
                drag.over = over;
                drag.epoch = drag.epoch.wrapping_add(1);
                cx.notify();
            }
            Some(drag)
                if drag.chat_id == payload.chat_id
                    && drag.computer == payload.computer
                    && drag.filter == payload.filter
                    && drag.profile_key == payload.profile_key
                    && drag.visible_ids.as_ref() == payload.visible_ids.as_ref() => {}
            _ => {
                self.pinned_session_drag_generation =
                    self.pinned_session_drag_generation.wrapping_add(1);
                self.pinned_session_drag = Some(PinnedSessionDragState {
                    computer: payload.computer.clone(),
                    chat_id: payload.chat_id.clone(),
                    visible_ids: payload.visible_ids.clone(),
                    from,
                    over,
                    prev_over: from,
                    epoch: 0,
                    filter: payload.filter.clone(),
                    profile_key: payload.profile_key.clone(),
                    pointer_y: None,
                    viewport_top: 0.0,
                    viewport_bottom: 0.0,
                    generation: self.pinned_session_drag_generation,
                    autoscroll_active: false,
                });
                cx.notify();
            }
        }
    }

    pub(super) fn track_pinned_session_drag_pointer(
        &mut self,
        payload: SidebarSessionDrag,
        pointer_y: f32,
        viewport_top: f32,
        viewport_bottom: f32,
        cx: &mut Context<Self>,
    ) {
        if !payload.visible_ids.contains(&payload.chat_id) {
            return;
        }
        let scroll_top = -f32::from(self.sidebar_scroll.offset().y);
        let rel_y = pinned_session_pointer_y(pointer_y, viewport_top, scroll_top);
        let heights = self
            .rows_ref(&payload.computer)
            .map(|rows| rows.pinned_heights.clone())
            .unwrap_or_default();
        let inside_pinned_section = row_drop_index(rel_y, &heights, false).is_some();
        let Some(over) = row_drop_index(rel_y, &heights, true) else {
            if let Some(drag) = self.pinned_session_drag.as_mut() {
                drag.pointer_y = None;
                drag.autoscroll_active = false;
            }
            return;
        };

        self.update_pinned_session_drag(&payload, over, cx);
        if !inside_pinned_section {
            if let Some(drag) = self.pinned_session_drag.as_mut() {
                drag.pointer_y = None;
                drag.autoscroll_active = false;
            }
            return;
        }
        let delta = pinned_drag_scroll_delta(pointer_y, viewport_top, viewport_bottom);
        let Some(drag) = self.pinned_session_drag.as_mut() else {
            return;
        };
        drag.pointer_y = Some(pointer_y);
        drag.viewport_top = viewport_top;
        drag.viewport_bottom = viewport_bottom;
        let should_start = delta != 0.0 && !drag.autoscroll_active;
        let generation = drag.generation;
        if should_start {
            drag.autoscroll_active = true;
            self.start_pinned_session_autoscroll(generation, cx);
        }
    }

    fn start_pinned_session_autoscroll(&mut self, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(
                        super::SIDEBAR_DRAG_SCROLL_FRAME_MS,
                    ))
                    .await;
                let keep_running = this
                    .update(cx, |shell, cx| {
                        shell.pinned_session_autoscroll_tick(generation, cx)
                    })
                    .unwrap_or(false);
                if !keep_running {
                    break;
                }
            }
        })
        .detach();
    }

    fn pinned_session_autoscroll_tick(&mut self, generation: u64, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.pinned_session_drag.as_ref() else {
            return false;
        };
        if drag.generation != generation || !cx.has_active_drag() {
            if let Some(drag) = self.pinned_session_drag.as_mut() {
                drag.autoscroll_active = false;
            }
            return false;
        }
        let Some(pointer_y) = drag.pointer_y else {
            if let Some(drag) = self.pinned_session_drag.as_mut() {
                drag.autoscroll_active = false;
            }
            return false;
        };
        let viewport_top = drag.viewport_top;
        let viewport_bottom = drag.viewport_bottom;
        let delta = pinned_drag_scroll_delta(pointer_y, viewport_top, viewport_bottom);
        let scroll_top = -f32::from(self.sidebar_scroll.offset().y);
        let max_scroll = f32::from(self.sidebar_scroll.max_offset().y);
        let Some(next_scroll) = pinned_drag_scroll_step(
            true,
            generation,
            drag.generation,
            scroll_top,
            max_scroll,
            delta,
        ) else {
            if let Some(drag) = self.pinned_session_drag.as_mut() {
                drag.autoscroll_active = false;
            }
            return false;
        };

        let rel_y = pinned_session_pointer_y(pointer_y, viewport_top, next_scroll);
        let heights = self
            .pinned_session_drag
            .as_ref()
            .and_then(|drag| self.rows_ref(&drag.computer))
            .map(|rows| rows.pinned_heights.clone())
            .unwrap_or_default();
        let Some(over) = row_drop_index(rel_y, &heights, false) else {
            if let Some(drag) = self.pinned_session_drag.as_mut() {
                drag.autoscroll_active = false;
            }
            return false;
        };

        let offset = self.sidebar_scroll.offset();
        self.sidebar_scroll
            .set_offset(gpui::point(offset.x, px(-next_scroll)));
        if let Some(drag) = self.pinned_session_drag.as_mut()
            && drag.over != over
        {
            drag.prev_over = drag.over;
            drag.over = over;
            drag.epoch = drag.epoch.wrapping_add(1);
        }
        cx.notify();
        true
    }

    pub(super) fn pinned_session_drag_is_valid(&self, cx: &App) -> bool {
        let Some(drag) = self.pinned_session_drag.as_ref() else {
            return true;
        };
        let Some(on) = &self.row_computer(&drag.computer, cx) else {
            return false;
        };
        if !self.pinned_open
            || drag.filter != self.settings.space_filter
            || self.active_sidebar_pin_profile_key(on, cx).as_deref() != Some(&drag.profile_key)
        {
            return false;
        }
        let current_pins = self.sidebar_pins_for_profile(on, &drag.profile_key, cx);
        let state = on.source.read(cx);
        let visible_ids: HashSet<String> = self
            .computer_sidebar_chats(on, state, Utc::now(), drag.filter.as_deref(), cx)
            .into_iter()
            .map(|(_, chat)| chat.id.clone())
            .collect();
        let current_ids = current_pins
            .iter()
            .filter(|id| visible_ids.contains(id.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        pinned_drag_snapshot_is_valid(&drag.chat_id, drag.visible_ids.as_ref(), &current_ids)
    }

    pub(super) fn cancel_pinned_session_drag(&mut self, cx: &mut Context<Self>) {
        if self.pinned_session_drag.take().is_some() {
            self.pinned_session_drag_generation =
                self.pinned_session_drag_generation.wrapping_add(1);
            cx.notify();
        }
    }

    /// The filter's scrollable rows: "All projects", then projects matching
    /// the search (ranked — `popover::filter_indices`) — one row per
    /// repository across devices, carrying its local-first checkout's id. "All"
    /// only shows on an empty query (searching means hunting a project). The
    /// "New project" action is not a row here — the card renders it as a
    /// pinned footer.
    fn spaces_menu_rows(&self, cx: &App) -> Vec<SpacesMenuRow> {
        let query = self
            .spaces_menu
            .get()
            .map(|menu| menu.search.read(cx).text().to_string())
            .unwrap_or_default();
        let mut seen = HashSet::new();
        let mut projects = self.sidebar_project_spaces(cx);
        projects.retain(|space| seen.insert(remote_workspaces::shared_project_key(space)));
        projects.sort_by_key(|space| (space.display_name().to_lowercase(), space.id.clone()));
        let names: Vec<String> = projects
            .iter()
            .map(|space| space.display_name().to_owned())
            .collect();
        let mut rows: Vec<SpacesMenuRow> = Vec::new();
        if query.trim().is_empty() {
            rows.push(SpacesMenuRow::All);
        }
        rows.extend(
            popover::filter_indices(&query, &names)
                .into_iter()
                .map(|ix| {
                    SpacesMenuRow::Space(remote_workspaces::project_filter_id(&projects[ix]))
                }),
        );
        rows
    }

    /// The repository the sidebar filter names, if any — any checkout's row
    /// selects (and reads as) the whole project.
    fn space_filter_key(&self, cx: &App) -> Option<String> {
        let id = self.settings.space_filter.as_deref()?;
        Some(
            self.sidebar_filter_space(id, cx)
                .as_ref()
                .map_or_else(|| id.to_owned(), remote_workspaces::shared_project_key),
        )
    }

    /// The project key of a menu row's space id.
    fn space_row_key(&self, id: &str, cx: &App) -> String {
        self.sidebar_filter_space(id, cx)
            .as_ref()
            .map_or_else(|| id.to_owned(), remote_workspaces::shared_project_key)
    }

    pub(super) fn open_spaces_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_sidebar_view_menu(cx);
        // "PaletteSearch" context: ↑↓/⏎ stay unbound in the input and bubble
        // to the card's key handler.
        let search =
            cx.new(|cx| ComposerInput::with_context("Search projects…", "PaletteSearch", cx));
        let search_events = cx.subscribe(&search, |this: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                if let Some(menu) = this.spaces_menu.open_mut() {
                    menu.active = 0;
                }
                cx.notify();
            }
        });
        // The highlight starts ON the current filter row.
        let current = self.space_filter_key(cx);
        let handle = search.read(cx).focus_handle(cx);
        self.spaces_menu.open(SpacesMenu {
            search,
            active: 0,
            focus: cx.focus_handle(),
            list_scroll: gpui::ScrollHandle::new(),
            _search_events: search_events,
        });
        // Fresh handle at the top — don't let the stale rail baseline read
        // the reopen as scrolling.
        self.spaces_menu_bar.clear_scroll_baseline();
        let rows = self.spaces_menu_rows(cx);
        let start = match &current {
            None => 0,
            Some(key) => rows
                .iter()
                .position(|row| matches!(row, SpacesMenuRow::Space(s) if self.space_row_key(s, cx) == *key))
                .unwrap_or(0),
        };
        if let Some(menu) = self.spaces_menu.open_mut() {
            menu.active = start;
        }
        // Focusable before first paint (the add-space palette's proven order).
        window.focus(&handle, cx);
        cx.notify();
    }

    fn activate_spaces_menu_row(&mut self, row: SpacesMenuRow, cx: &mut Context<Self>) {
        match row {
            SpacesMenuRow::All => self.set_space_filter(None, cx),
            SpacesMenuRow::Space(id) => self.set_space_filter(Some(id), cx),
            SpacesMenuRow::AddSpace => {
                self.close_spaces_menu(cx);
                self.open_add_space(cx);
            }
        }
    }

    /// Dropdown keys (bubbling from the focused search input): ↑↓ navigate,
    /// ⏎ activates the highlighted row, esc closes.
    fn spaces_menu_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        // The card stays mounted (and focused) through the exit animation —
        // keys must not drive a dying menu.
        if !self.spaces_menu.is_open() {
            return;
        }
        let key = popover::classify_key(
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        );
        match key {
            popover::MenuKey::Escape => {
                self.close_spaces_menu(cx);
                cx.stop_propagation();
            }
            popover::MenuKey::Up | popover::MenuKey::Down => {
                let rows = self.spaces_menu_rows(cx);
                // +1: the pinned footer stays in the nav order, exactly as
                // when it was the list's last row.
                let count = rows.len() + 1;
                let delta = if key == popover::MenuKey::Up { -1 } else { 1 };
                if let Some(menu) = self.spaces_menu.open_mut() {
                    menu.active = popover::menu_step(Some(menu.active), count, delta).unwrap_or(0);
                    // The footer renders below the scroller — only in-list
                    // rows can be scrolled to (the footer index would leave
                    // a request pending against a row that never exists).
                    if menu.active < rows.len() {
                        menu.list_scroll.scroll_to_item(menu.active);
                    }
                    cx.notify();
                }
            }
            popover::MenuKey::Enter | popover::MenuKey::ModEnter => {
                let active = self.spaces_menu.get().map(|m| m.active).unwrap_or(0);
                let rows = self.spaces_menu_rows(cx);
                // One past the scrollable rows is the pinned footer.
                let row = if active < rows.len() {
                    rows[active].clone()
                } else {
                    SpacesMenuRow::AddSpace
                };
                self.activate_spaces_menu_row(row, cx);
            }
            popover::MenuKey::Backspace | popover::MenuKey::Other => {}
        }
    }

    pub(super) fn close_sidebar_view_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(menu) = self.sidebar_view_menu.open_mut() {
            menu.hover_intent.reset();
        }
        if self.sidebar_view_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.sidebar_view_menu);
            cx.notify();
        }
    }

    pub(super) fn open_sidebar_view_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_spaces_menu(cx);
        let focus = cx.focus_handle();
        self.sidebar_view_menu.open(SidebarViewMenu {
            submenu: None,
            submenu_active: None,
            submenu_bounds: None,
            submenu_on_left: false,
            hover_intent: popover::HoverIntent::default(),
            active: None,
            focus: focus.clone(),
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn activate_sidebar_view_row(&mut self, row: SidebarViewRow, cx: &mut Context<Self>) {
        if let Some(menu) = self.sidebar_view_menu.open_mut() {
            menu.hover_intent.cancel();
        }
        self.cancel_sidebar_session_transfer(cx);
        self.cancel_pinned_session_drag(cx);
        match row {
            SidebarViewRow::LayoutStandard => {
                self.close_sidebar_view_menu(cx);
                self.set_sidebar_layout(zuse_protocol::activity::SidebarLayout::Standard, cx)
            }
            SidebarViewRow::LayoutActivity => {
                self.close_sidebar_view_menu(cx);
                self.set_sidebar_layout(zuse_protocol::activity::SidebarLayout::Activity, cx)
            }
            SidebarViewRow::ShowWorking => {
                self.settings.sidebar_show_working = !self.settings.sidebar_show_working;
                self.sync_computer_sidebar_layout(cx);
            }
            SidebarViewRow::ByProject => {
                self.settings.sidebar_organization = SidebarOrganization::ByProject
            }
            SidebarViewRow::ShowProjectLabel => {
                self.settings.sidebar_show_project_label = !self.settings.sidebar_show_project_label
            }
            SidebarViewRow::Compact => {
                self.settings.sidebar_compact = !self.settings.sidebar_compact
            }
            SidebarViewRow::ShowProjectIcon => {
                self.settings.sidebar_show_project_icon = !self.settings.sidebar_show_project_icon
            }
            // A secondary toggle: off returns to the Projects view.
            SidebarViewRow::ByDevice => {
                self.settings.sidebar_organization =
                    if self.settings.sidebar_organization == SidebarOrganization::ByDevice {
                        SidebarOrganization::ByProject
                    } else {
                        SidebarOrganization::ByDevice
                    }
            }
            SidebarViewRow::InOneList => {
                self.settings.sidebar_organization = SidebarOrganization::InOneList
            }
            SidebarViewRow::LastUpdated => self.settings.sidebar_sort = SidebarSort::LastUpdated,
            SidebarViewRow::Created => self.settings.sidebar_sort = SidebarSort::Created,
            SidebarViewRow::ShowBranch => {
                self.settings.sidebar_show_branch = !self.settings.sidebar_show_branch
            }
            SidebarViewRow::ShowPullRequest => {
                self.settings.sidebar_show_pull_request = !self.settings.sidebar_show_pull_request
            }
            SidebarViewRow::ShowHarness => {
                self.settings.sidebar_show_harness = !self.settings.sidebar_show_harness
            }
            SidebarViewRow::DensityCompact => {
                self.settings.sidebar_project_density = SidebarDensity::Compact
            }
            SidebarViewRow::DensityDetailed => {
                self.settings.sidebar_project_density = SidebarDensity::Detailed
            }
            SidebarViewRow::ShowProjectFilter => {
                self.settings.sidebar_show_project_filter =
                    !self.settings.sidebar_show_project_filter;
                // A hidden filter must not keep narrowing the list unseen.
                if !self.settings.sidebar_show_project_filter {
                    self.set_space_filter(None, cx);
                }
            }
        }
        self.schedule_save(cx);
        if row.closes_submenu() {
            if let Some(menu) = self.sidebar_view_menu.open_mut() {
                menu.submenu = None;
                menu.submenu_active = None;
                menu.submenu_bounds = None;
                menu.hover_intent.cancel();
            }
        }
        cx.notify();
    }

    fn open_sidebar_view_submenu(&mut self, item: usize, keyboard: bool, cx: &mut Context<Self>) {
        let organization = self.settings.sidebar_organization;
        let layout = self.settings.sidebar_layout;
        if let Some(menu) = self.sidebar_view_menu.open_mut() {
            menu.hover_intent.reset();
            menu.active = Some(item);
            menu.submenu = sidebar_view_group(item, organization, layout)
                .is_some()
                .then_some(item);
            menu.submenu_active = keyboard.then_some(0);
            menu.submenu_bounds = None;
            cx.notify();
        }
    }

    fn hover_sidebar_view_group(
        &mut self,
        group: usize,
        pointer: gpui::Point<gpui::Pixels>,
        moved: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.sidebar_view_menu.open_mut() else {
            return;
        };
        let action = if moved {
            menu.hover_intent.moved(
                menu.submenu.as_ref(),
                &group,
                pointer,
                menu.submenu_bounds,
                menu.submenu_on_left,
            )
        } else {
            menu.hover_intent.enter(
                menu.submenu.as_ref(),
                &group,
                pointer,
                menu.submenu_bounds,
                menu.submenu_on_left,
            )
        };
        match action {
            popover::HoverAction::None => {}
            popover::HoverAction::Open => {
                self.open_sidebar_view_submenu(group, false, cx);
                if let Some(menu) = self.sidebar_view_menu.open_mut() {
                    menu.hover_intent.record_origin(pointer);
                }
            }
            popover::HoverAction::Defer => {
                let source = menu.submenu;
                menu.hover_intent.defer(cx, move |this, cx| {
                    if this.sidebar_view_menu.open_mut().is_some_and(|menu| {
                        menu.submenu == source && menu.hover_intent.pending() == Some(&group)
                    }) {
                        this.open_sidebar_view_submenu(group, false, cx);
                        if let Some(menu) = this.sidebar_view_menu.open_mut() {
                            menu.hover_intent.record_origin(pointer);
                        }
                    }
                });
            }
        }
    }

    fn sidebar_view_menu_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let organization = self.settings.sidebar_organization;
        let layout = self.settings.sidebar_layout;
        let item_count = sidebar_view_item_count(layout);
        let Some(menu) = self.sidebar_view_menu.open_mut() else {
            return;
        };
        menu.hover_intent.cancel();
        let key = match popover::classify_key(
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        ) {
            popover::MenuKey::Up => "up",
            popover::MenuKey::Down => "down",
            _ => event.keystroke.key.as_str(),
        };
        match key {
            "escape" | "left" => {
                if menu.submenu.take().is_some() {
                    menu.submenu_active = None;
                    menu.submenu_bounds = None;
                    cx.notify();
                } else if key == "escape" {
                    self.close_sidebar_view_menu(cx);
                }
            }
            "up" | "down" => {
                let delta = if key == "up" { -1 } else { 1 };
                if let Some((_, range)) = menu
                    .submenu
                    .and_then(|item| sidebar_view_group(item, organization, layout))
                {
                    menu.submenu_active =
                        popover::menu_step(menu.submenu_active, range.len(), delta);
                } else {
                    menu.active = popover::menu_step(menu.active, item_count, delta);
                }
                cx.notify();
            }
            "right" | "enter" | "space" => {
                if let Some((_, range)) = menu
                    .submenu
                    .and_then(|item| sidebar_view_group(item, organization, layout))
                {
                    if key == "enter"
                        && let Some(choice) = menu.submenu_active
                    {
                        let row = SIDEBAR_VIEW_ROWS[range.start + choice];
                        self.activate_sidebar_view_row(row, cx);
                    }
                } else {
                    let item = menu.active.unwrap_or(0);
                    let pressed = key != "right" && !event.is_held;
                    match sidebar_view_item(item, organization, layout)
                        .unwrap_or(SidebarViewItem::CreateSection)
                    {
                        SidebarViewItem::Group(_) => {
                            if key != "space" {
                                self.open_sidebar_view_submenu(item, true, cx);
                            }
                        }
                        SidebarViewItem::Row(row) => {
                            if pressed {
                                self.activate_sidebar_view_row(row, cx);
                            }
                        }
                        SidebarViewItem::CreateSection => {
                            if pressed {
                                self.open_section_dialog(&self.own_rows(), None, cx);
                            }
                        }
                    }
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The view options card: the View choice (Projects / Threads) leads,
    /// then the Sort and Show submenus, the device grouping and Compact
    /// toggles, and Create Section.
    fn render_sidebar_view_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = &theme.for_popup();
        let Some(menu_state) = self.sidebar_view_menu.get() else {
            return div().into_any_element();
        };
        let active = menu_state.active;
        let submenu = menu_state.submenu;
        let submenu_active = menu_state.submenu_active;
        let on_left = menu_state.submenu_on_left;
        let focus = menu_state.focus.clone();
        let organization = self.settings.sidebar_organization;
        let sort = self.settings.sidebar_sort;

        // Indexed like `SIDEBAR_VIEW_ROWS`.
        let labels = [
            "Last updated",
            "Created",
            "Branch",
            "Pull request",
            "Harness",
            "Project icon",
            "Location",
            "Project filter",
            "Compact",
            "Detailed",
        ];
        let icons = [
            icons::CLOCK_CIRCLE,
            icons::CALENDAR,
            icons::GIT_BRANCH,
            icons::PULL_REQUEST,
            icons::AGENT,
            icons::PROJECT_DEFAULT,
            // Location names the host: the remote glyph sidebar rows wear.
            icons::REMOTE_SERVER,
            icons::FOLDER,
            icons::LIST,
            icons::CHECKLIST,
        ];
        let selected = [
            sort == SidebarSort::LastUpdated,
            sort == SidebarSort::Created,
            self.settings.sidebar_show_branch,
            self.settings.sidebar_show_pull_request,
            self.settings.sidebar_show_harness,
            self.settings.sidebar_show_project_icon,
            self.settings.sidebar_show_project_label,
            self.settings.sidebar_show_project_filter,
            self.settings.sidebar_project_density == SidebarDensity::Compact,
            self.settings.sidebar_project_density == SidebarDensity::Detailed,
        ];
        let sort_value = labels[selected[..2].iter().position(|v| *v).unwrap_or(0)];
        let density_value = labels[8 + selected[8..].iter().position(|v| *v).unwrap_or(1)];

        let layout = self.settings.sidebar_layout;
        let mut items: Vec<AnyElement> = Vec::new();
        items.push(
            popover::menu_heading(
                theme,
                if self.sidebar_activity() {
                    "Sidebar"
                } else {
                    "View"
                },
            )
            .into_any_element(),
        );
        for item in 0..sidebar_view_item_count(layout) {
            let Some(entry) = sidebar_view_item(item, organization, layout) else {
                continue;
            };
            if matches!(entry, SidebarViewItem::Row(SidebarViewRow::LayoutStandard))
                && !self.sidebar_activity()
            {
                items.push(popover::menu_separator().into_any_element());
                items.push(popover::menu_heading(theme, "Sidebar").into_any_element());
            }
            if let SidebarViewItem::Row(
                row @ (SidebarViewRow::LayoutStandard | SidebarViewRow::LayoutActivity),
            ) = entry
            {
                let activity = matches!(row, SidebarViewRow::LayoutActivity);
                let (label, glyph) = if activity {
                    ("Activity", icons::CHECKLIST)
                } else {
                    ("Standard", icons::FOLDER_TREE)
                };
                let current =
                    (layout == zuse_protocol::activity::SidebarLayout::Activity) == activity;
                items.push(
                    popover::menu_row_nav(
                        theme,
                        current,
                        active == Some(item),
                        format!("sidebar-view-item-{item}"),
                    )
                    .id(("sidebar-view-item", item))
                    .debug_selector(move || format!("sidebar-layout-{}", label.to_lowercase()))
                    .role(gpui::Role::MenuItemRadio)
                    .aria_label(label)
                    .aria_selected(current)
                    .h(px(30.0))
                    .py(px(0.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.activate_sidebar_view_row(row, cx);
                        this.close_sidebar_view_menu(cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        icon(glyph)
                            .size(px(15.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(div().flex_1().child(label))
                    .child(div().w(px(14.0)).flex_none().when(current, |el| {
                        el.child(
                            icon(icons::CHECK)
                                .size(px(14.0))
                                .text_color(theme.text_muted),
                        )
                    }))
                    .into_any_element(),
                );
                continue;
            }
            if matches!(
                entry,
                SidebarViewItem::Group(0)
                    | SidebarViewItem::Row(SidebarViewRow::ByDevice)
                    | SidebarViewItem::CreateSection
            ) {
                items.push(popover::menu_separator().into_any_element());
            }
            let highlighted = active == Some(item);
            let element: AnyElement = match entry {
                SidebarViewItem::Row(
                    row @ (SidebarViewRow::ByProject | SidebarViewRow::InOneList),
                ) => {
                    let (label, glyph) = if matches!(row, SidebarViewRow::ByProject) {
                        ("Projects", icons::FOLDER)
                    } else {
                        ("Threads", icons::LIST)
                    };
                    let current = organization == organization_for(row);
                    popover::menu_row_nav(
                        theme,
                        current,
                        highlighted,
                        format!("sidebar-view-item-{item}"),
                    )
                    .id(("sidebar-view-item", item))
                    .debug_selector(move || format!("sidebar-view-{}", label.to_lowercase()))
                    .role(gpui::Role::MenuItemRadio)
                    .aria_label(label)
                    .aria_selected(current)
                    .h(px(30.0))
                    .py(px(0.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_sidebar_view_submenu(item, false, cx);
                        if this.settings.sidebar_organization != organization_for(row) {
                            this.activate_sidebar_view_row(row, cx);
                        }
                        this.close_sidebar_view_menu(cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        icon(glyph)
                            .size(px(15.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(div().flex_1().child(label))
                    .child(div().w(px(14.0)).flex_none().when(current, |el| {
                        el.child(
                            icon(icons::CHECK)
                                .size(px(14.0))
                                .text_color(theme.text_muted),
                        )
                    }))
                    .into_any_element()
                }
                SidebarViewItem::Row(row) => {
                    // The secondary switches: device grouping and Compact.
                    let (label, on) = if matches!(row, SidebarViewRow::ByDevice) {
                        (
                            "Group by device",
                            organization == SidebarOrganization::ByDevice,
                        )
                    } else if matches!(row, SidebarViewRow::ShowWorking) {
                        ("Working section", self.settings.sidebar_show_working)
                    } else {
                        ("Compact", self.settings.sidebar_compact)
                    };
                    let toggle_id = if matches!(row, SidebarViewRow::ByDevice) {
                        "sidebar-view-by-device"
                    } else if matches!(row, SidebarViewRow::ShowWorking) {
                        "sidebar-view-working"
                    } else {
                        "sidebar-view-compact"
                    };
                    popover::menu_row_nav(theme, false, highlighted, toggle_id)
                        .id(toggle_id)
                        .h(px(30.0))
                        .py(px(0.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_sidebar_view_submenu(item, false, cx);
                            this.activate_sidebar_view_row(row, cx);
                            cx.stop_propagation();
                        }))
                        .child(div().flex_1().child(label))
                        .child(crate::settings::widgets::toggle_switch(
                            theme, on, toggle_id,
                        ))
                        .into_any_element()
                }
                SidebarViewItem::CreateSection => {
                    popover::menu_row_nav(theme, false, highlighted, "sidebar-create-section")
                        .h(px(30.0))
                        .py(px(0.0))
                        .id("sidebar-create-section")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_section_dialog(&this.own_rows(), None, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            icon(icons::PLUS)
                                .size(px(14.0))
                                .text_color(theme.text_muted),
                        )
                        .child(tr(cx, msg::native::create_section))
                        .into_any_element()
                }
                SidebarViewItem::Group(group) => {
                    let (label, range) = &SIDEBAR_VIEW_GROUPS[group];
                    let open = submenu == Some(item);
                    let entity = cx.entity().downgrade();
                    let exit_entity = cx.entity().downgrade();
                    let mut trigger = popover::menu_row_nav(
                        theme,
                        open,
                        highlighted,
                        format!("sidebar-view-group-{group}"),
                    )
                    .id(("sidebar-view-group", group))
                    .relative()
                    .h(px(30.0))
                    .py(px(0.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Match model settings: hover opens; clicking dismisses, including
                        // a sibling crossed during hover grace, without delayed reopening.
                        if let Some(menu) = this.sidebar_view_menu.open_mut() {
                            menu.active = Some(item);
                            menu.submenu = None;
                            menu.submenu_active = None;
                            menu.submenu_bounds = None;
                            menu.hover_intent.reset();
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(div().flex_1().child(*label))
                    .when(group == 0, |el| {
                        el.child(div().text_color(theme.text_muted).child(sort_value))
                    })
                    .when(group == SIDEBAR_VIEW_DENSITY_GROUP, |el| {
                        el.child(div().text_color(theme.text_muted).child(density_value))
                    })
                    .child(
                        icon(icons::ALT_ARROW_RIGHT)
                            .size(px(12.0))
                            .text_color(theme.text_muted),
                    )
                    .child(
                        gpui::canvas(
                            move |bounds, window, cx| {
                                let left =
                                    bounds.right() + px(244.0) > window.viewport_size().width;
                                let _ = entity.update(cx, |this, cx| {
                                    if let Some(menu) = this.sidebar_view_menu.open_mut() {
                                        if menu.submenu_on_left != left {
                                            menu.submenu_on_left = left;
                                            cx.notify();
                                        }
                                    }
                                });
                            },
                            move |trigger, _, window, _| {
                                if !open {
                                    return;
                                }
                                window.on_mouse_event(
                                    move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                                        if phase != gpui::DispatchPhase::Bubble {
                                            return;
                                        }
                                        let _ = exit_entity.update(cx, |this, cx| {
                                            let Some(menu) = this.sidebar_view_menu.open_mut()
                                            else {
                                                return;
                                            };
                                            if menu.submenu != Some(item)
                                                || menu.hover_intent.contains_pointer(
                                                    trigger,
                                                    menu.submenu_bounds,
                                                    event.position,
                                                    menu.submenu_on_left,
                                                )
                                            {
                                                return;
                                            }
                                            menu.hover_intent.reset();
                                            menu.submenu = None;
                                            menu.submenu_bounds = None;
                                            menu.submenu_active = None;
                                            menu.active = None;
                                            cx.notify();
                                        });
                                    },
                                );
                            },
                        )
                        .absolute()
                        .inset_0(),
                    );
                    if open {
                        let mut choices = Vec::new();
                        for (choice, ix) in range.clone().enumerate() {
                            let row = SIDEBAR_VIEW_ROWS[ix];
                            choices.push(
                                popover::menu_row_nav(
                                    theme,
                                    selected[ix],
                                    submenu_active == Some(choice),
                                    format!("sidebar-view-row-{ix}"),
                                )
                                .id(("sidebar-view-row", ix))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.activate_sidebar_view_row(row, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    icon(icons[ix])
                                        .size(px(15.0))
                                        .flex_none()
                                        .text_color(theme.text_muted),
                                )
                                .child(div().flex_1().child(labels[ix]))
                                .child(
                                    div().w(px(14.0)).flex_none().when(selected[ix], |el| {
                                        el.child(
                                            icon(icons::CHECK)
                                                .size(px(14.0))
                                                .text_color(theme.text_muted),
                                        )
                                    }),
                                ),
                            );
                        }
                        let entity = cx.entity().downgrade();
                        let child = popover::popover_card(theme)
                            .w(px(232.0))
                            .relative()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(popover::menu_heading(theme, label))
                            .children(choices)
                            .child(
                                gpui::canvas(
                                    move |bounds, _, cx| {
                                        let _ = entity.update(cx, |this, _| {
                                            if let Some(menu) = this.sidebar_view_menu.open_mut() {
                                                menu.submenu_bounds = Some(bounds);
                                            }
                                        });
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            );
                        trigger = trigger.child(popover::nested_menu(
                            format!("sidebar-view-child-{group}"),
                            child.into_any_element(),
                            on_left,
                        ));
                    }
                    trigger.into_any_element()
                }
            };
            // Every top-level row takes part in the submenu hover intent, so
            // moving onto a sibling closes an open submenu.
            items.push(
                div()
                    .id(("sidebar-view-hover", item))
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        if *hovered {
                            this.hover_sidebar_view_group(item, window.mouse_position(), false, cx);
                        } else if let Some(menu) = this.sidebar_view_menu.open_mut() {
                            menu.hover_intent.leave(&item);
                        }
                    }))
                    .on_mouse_move(
                        cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                            this.hover_sidebar_view_group(item, event.position, true, cx);
                        }),
                    )
                    .child(element)
                    .into_any_element(),
            );
        }
        popover::popover_card(theme)
            .w(px(184.0))
            .track_focus(&focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                this.sidebar_view_menu_key(event, cx)
            }))
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                if !this
                    .sidebar_view_menu
                    .get()
                    .and_then(|m| m.submenu_bounds)
                    .is_some_and(|bounds| bounds.contains(&event.position))
                {
                    this.close_sidebar_view_menu(cx);
                }
            }))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(items)
            .into_any_element()
    }

    /// The sidebar's space-filter row: current filter ("All projects" or the
    /// space's name), the dropdown floating beneath while open.
    /// Sits OUTSIDE the sidebar's scroll region so the float never clips.
    pub(super) fn render_spaces_filter(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The heading's folder button sets the filter; this row only stands
        // while a project is selected, naming it and offering the way back.
        if !self.settings.sidebar_show_project_filter || self.settings.space_filter.is_none() {
            return div().flex_none().into_any_element();
        }
        let filter = self.settings.space_filter.clone();
        // The filtered project's artwork and name, as its dropdown row
        // draws them, plus the offline glyph when no host is reachable.
        let (label, space, offline): (SharedString, Option<zuse_protocol::Space>, bool) = {
            let state = self.state.read(cx);
            match filter
                .as_deref()
                .and_then(|id| self.sidebar_filter_space(id, cx))
            {
                Some(space) => {
                    let offline = !self.sidebar_project_online(&space, cx);
                    (
                        state
                            .representative_space(&space)
                            .display_name()
                            .to_string()
                            .into(),
                        Some(space.clone()),
                        offline,
                    )
                }
                None => (SharedString::from("Project unavailable"), None, false),
            }
        };
        let art = match &space {
            Some(space) => self.project_artwork(Some(space), false, cx),
            None => icon(icons::FOLDER)
                .size(px(14.0))
                .text_color(theme.text_muted)
                .into_any_element(),
        };
        let open = self.spaces_menu.is_open();

        // A filter chip, not a heading: it must never read as a project
        // group above the Threads list. The chip reopens the project menu;
        // its × clears the filter.
        let trigger = div()
            .id("spaces-filter")
            .debug_selector(|| "spaces-filter".into())
            .flex_1()
            .min_w_0()
            .h(px(26.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .rounded(px(7.0))
            .pl(px(6.0))
            .pr(px(2.0))
            .border_1()
            .border_color(theme.border_strong)
            .text_size(crate::typography::text_xs())
            .text_color(motion::hover_blend(
                "spaces-filter",
                theme.text,
                theme.text_strong,
            ))
            .bg(if open {
                theme.glass_hover()
            } else {
                motion::hover_blend(
                    "spaces-filter",
                    theme.glass_hover().opacity(0.0),
                    theme.glass_hover(),
                )
            })
            .on_hover(motion::hover_listener("spaces-filter"))
            .cursor_pointer()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.spaces_menu.note_trigger_press()),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                // A press that found the menu open closes it (the card's
                // mouse-down-out already began the close) — never reopen.
                if this.spaces_menu.take_press_was_open() {
                    this.close_spaces_menu(cx);
                } else {
                    this.open_spaces_menu(window, cx);
                }
            }))
            .child(div().size(px(16.0)).flex_none().child(art))
            // flex_1 gives long space names a bound to fade against.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(super::sidebar_faded_label(
                        "spaces-filter-label".into(),
                        false,
                        label,
                    ))
                    // Disconnected glyph, not the word (user request).
                    .when(offline, |el| {
                        el.child(
                            icon(icons::WIFI_OFF)
                                .size(px(12.0))
                                .flex_none()
                                .text_color(theme.warning.opacity(0.8)),
                        )
                    }),
            )
            .child(
                div()
                    .id("spaces-filter-clear")
                    .debug_selector(|| "spaces-filter-clear".into())
                    .role(gpui::Role::Button)
                    .aria_label(tr(cx, msg::native::clear_project_filter))
                    .size(px(20.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .text_color(theme.text_muted)
                    .hover(|el| el.bg(theme.glass_hover()).text_color(theme.text))
                    .tip("Clear filter")
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_space_filter(None, cx);
                    }))
                    .child(
                        icon(icons::CLOSE)
                            .size(px(12.0))
                            .text_color(theme.text_muted),
                    ),
            );
        let trigger = if self.spaces_menu.get().is_some() {
            let closing = self.spaces_menu.closing_since();
            let menu = self.render_spaces_menu(theme, cx);
            trigger.relative().child(popover::anchored_menu_below(
                "spaces-filter-menu",
                menu,
                closing,
            ))
        } else {
            trigger
        };

        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .px(px(Theme::SPACE_SM))
            .pt(px(8.0))
            .pb(px(4.0))
            .child(trigger)
            .into_any_element()
    }

    /// The thread list's quiet controls, at the end of its title: view
    /// options, the project filter (Threads), New project and New chat.
    /// The list's section heading: the current view's name, then the
    /// list's quiet controls — the project filter (Threads), view options
    /// (where the View choice lives), New project (Projects) and New chat.
    pub(super) fn render_sidebar_modes(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let organization = self.settings.sidebar_organization;
        let activity = self.sidebar_activity();
        let projects = !activity && organization == SidebarOrganization::ByProject;
        let label = match organization {
            _ if activity => "Activity",
            SidebarOrganization::ByProject => "Projects",
            SidebarOrganization::InOneList => "Threads",
            SidebarOrganization::ByDevice => "Devices",
        };
        let filter_button = ((activity || organization == SidebarOrganization::InOneList)
            && self.settings.sidebar_show_project_filter)
            .then(|| self.render_spaces_filter_button(theme, cx));
        let view_trigger = self.render_sidebar_view_trigger(theme, cx);
        // "…" leads, then the project filter, then new: the filter sits in
        // the middle of the heading's actions.
        sidebar_section_heading(theme, label, "sidebar-view-label")
            .child(view_trigger)
            .children(filter_button)
            .when(projects, |el| {
                el.child(
                    sidebar_header_button("sidebar-new-project", icons::FOLDER_WITH_FILES, theme)
                        .aria_label(tr(cx, msg::projects::projects_sidebar_new_project))
                        .tip("New project")
                        .on_click(cx.listener(|this, _, _, cx| this.open_add_space(cx))),
                )
            })
            .child(
                sidebar_header_button("sidebar-new-chat", icons::PLUS, theme)
                    .relative()
                    .child(crate::tour::anchor(crate::tour::Anchor::NewChat))
                    .aria_label(tr(cx, msg::chat::chat_view_new_chat))
                    .tip(ShortcutId::NewSession.label())
                    .on_click(cx.listener(|this, _, _, cx| this.open_new_session(None, cx))),
            )
            .into_any_element()
    }

    /// The one-list project filter as a header icon: the funnel tints while
    /// a project is selected, and opens the same searchable project menu.
    fn render_spaces_filter_button(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let active = self.settings.space_filter.is_some();
        let open = self.spaces_menu.is_open();
        let trigger = sidebar_header_button_tinted(
            "spaces-filter-button",
            icons::FOLDER,
            if active { theme.text } else { theme.text_muted },
            theme,
        )
        .debug_selector(|| "spaces-filter-button".into())
        .aria_label(tr(cx, msg::native::filter_by_project))
        .aria_expanded(open)
        .when(active || open, |el| el.bg(theme.glass_hover()))
        .tip("Filter by project")
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, _| this.spaces_menu.note_trigger_press()),
        )
        .on_click(cx.listener(|this, _, window, cx| {
            if this.spaces_menu.take_press_was_open() {
                this.close_spaces_menu(cx);
            } else {
                this.open_spaces_menu(window, cx);
            }
        }));
        if self.spaces_menu.get().is_some() {
            let closing = self.spaces_menu.closing_since();
            let menu = self.render_spaces_menu(theme, cx);
            // Opens beside its own icon, like the "…" view menu, instead of
            // over the thread list.
            trigger
                .relative()
                .child(popover::anchored_menu_right(
                    "spaces-filter-menu",
                    menu,
                    closing,
                ))
                .into_any_element()
        } else {
            trigger.into_any_element()
        }
    }

    /// Open the sidebar's detailed organization and visibility options.
    pub(super) fn render_sidebar_view_trigger(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view_open = self.sidebar_view_menu.is_open();
        let view_focus = self.sidebar_view_trigger_focus.clone();
        let view_trigger = div()
            .id("sidebar-view-options")
            .debug_selector(|| "sidebar-view-options".into())
            .role(gpui::Role::Button)
            .aria_label(tr(cx, msg::native::view_options))
            .aria_expanded(view_open)
            .track_focus(&view_focus)
            .size(px(22.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border.opacity(0.0))
            .focus_visible(|el| el.border_color(theme.border_strong))
            .cursor_pointer()
            .text_color(theme.text_muted)
            .bg(if view_open {
                theme.glass_hover()
            } else {
                theme.glass_hover().opacity(0.0)
            })
            .hover(|el| el.bg(theme.glass_hover()))
            // Over the titlebar's drag strip: block it, as the other titlebar
            // controls do, so a click never starts a window drag.
            .occlude()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    window.prevent_default();
                    this.sidebar_view_menu.note_trigger_press();
                }),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                if this.sidebar_view_menu.take_press_was_open() {
                    this.close_sidebar_view_menu(cx);
                } else {
                    this.open_sidebar_view_menu(window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if matches!(
                    event.keystroke.key.to_ascii_lowercase().as_str(),
                    "enter" | "space" | "arrowdown"
                ) {
                    cx.stop_propagation();
                    if this.sidebar_view_menu.is_open()
                        && !event.keystroke.key.eq_ignore_ascii_case("arrowdown")
                    {
                        this.close_sidebar_view_menu(cx);
                    } else if !this.sidebar_view_menu.is_open() {
                        this.open_sidebar_view_menu(window, cx);
                    }
                }
            }))
            .anchored_tooltip(crate::tooltip::Placement::Below, |_, cx| {
                cx.new(|_| SidebarViewOptionsTooltip).into()
            })
            .tooltip_show_delay(std::time::Duration::from_millis(350))
            .child(
                icon(icons::MORE_HORIZONTAL)
                    .size(px(14.0))
                    .text_color(theme.text_muted),
            );
        let view_trigger = if self.sidebar_view_menu.get().is_some() {
            let closing = self.sidebar_view_menu.closing_since();
            let menu = self.render_sidebar_view_menu(theme, cx);
            view_trigger.relative().child(popover::anchored_menu_right(
                "sidebar-view-options-menu",
                menu,
                closing,
            ))
        } else {
            view_trigger
        };
        view_trigger.into_any_element()
    }

    /// The dropdown card: search on top, "All projects" + space rows (check on
    /// the active filter; right-click for rename/remove) + "New project".
    fn render_spaces_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = &theme.for_popup();
        let (search, active, focus, list_scroll) = {
            let Some(menu) = self.spaces_menu.get() else {
                return div().into_any_element();
            };
            (
                menu.search.clone(),
                menu.active,
                menu.focus.clone(),
                menu.list_scroll.clone(),
            )
        };
        let rows = self.spaces_menu_rows(cx);
        let scrollbar = popover::rail(self, "spaces-menu-scrollbar", theme, cx);
        let filter = self.settings.space_filter.clone();
        let filter_key = self.space_filter_key(cx);
        // Each row is a whole repository: its artwork and name, plus the
        // offline glyph when no device holding it is reachable. Consume
        // `rows` to avoid cloning the list children per frame.
        let details: Vec<(
            SpacesMenuRow,
            SharedString,
            Option<zuse_protocol::Space>,
            bool,
            bool,
        )> = {
            let state = self.state.read(cx);
            rows.into_iter()
                .map(|row| match row {
                    SpacesMenuRow::All => (
                        SpacesMenuRow::All,
                        SharedString::from("All projects"),
                        None,
                        false,
                        filter.is_none(),
                    ),
                    SpacesMenuRow::Space(id) => match self.sidebar_filter_space(&id, cx) {
                        Some(space) => {
                            let key = remote_workspaces::shared_project_key(&space);
                            let selected = filter_key.as_deref() == Some(key.as_str());
                            let offline = !self.sidebar_project_online(&space, cx);
                            (
                                SpacesMenuRow::Space(id),
                                state
                                    .representative_space(&space)
                                    .display_name()
                                    .to_string()
                                    .into(),
                                Some(space.clone()),
                                offline,
                                selected,
                            )
                        }
                        None => {
                            let selected = filter.as_deref() == Some(id.as_str());
                            (
                                SpacesMenuRow::Space(id),
                                SharedString::from("?"),
                                None,
                                false,
                                selected,
                            )
                        }
                    },
                    // spaces_menu_rows never yields this variant — the
                    // footer is rendered by the card, not the list.
                    SpacesMenuRow::AddSpace => unreachable!(),
                })
                .collect()
        };
        // The pinned footer's keyboard-nav index: one past the last
        // scrollable row, its permanent place at the end of the nav order.
        let add_index = details.len();
        let profile = self.active_sidebar_pin_profile_key(&self.own_rows(), cx);
        let icons: Vec<AnyElement> = details
            .iter()
            .map(|(_, _, space, _, selected)| match space {
                Some(space) => self.project_icons.render(
                    &self.state,
                    Some(space),
                    profile.clone(),
                    *selected,
                    cx,
                ),
                None => icon(icons::FOLDER)
                    .size(px(14.0))
                    .text_color(theme.text_muted)
                    .into_any_element(),
            })
            .collect();

        let list = popover::menu_scroll_host("spaces-menu-list-host")
            .on_hover(cx.listener(Self::on_spaces_menu_list_hover))
            .child(popover::faded_menu_list(
                &list_scroll,
                popover::menu_scroll_list("spaces-menu-list", &list_scroll)
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    // Five compact rows show before the list scrolls.
                    .max_h(px(5.0 * SPACES_MENU_ROW_HEIGHT + 8.0))
                    .children(details.into_iter().zip(icons).enumerate().map(
                        |(ix, ((row, label, _, offline, selected), art))| {
                            let menu_space = match &row {
                                SpacesMenuRow::Space(id) => self
                                    .computer_project_filter(&self.own_rows(), Some(id), cx)
                                    .filter(|id| self.state.read(cx).space_row(id).is_some()),
                                _ => None,
                            };
                            let activate = row;
                            popover::picker_row(
                                theme,
                                selected,
                                ix == active,
                                format!("spaces-menu-row-{ix}"),
                            )
                            .id(("spaces-menu-row", ix))
                            .debug_selector(move || format!("spaces-menu-row-{ix}"))
                            .min_h(px(SPACES_MENU_ROW_HEIGHT))
                            .py(px(0.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.activate_spaces_menu_row(activate.clone(), cx);
                            }))
                            .when_some(menu_space, |el, space_id| {
                                el.on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                        this.space_menu_active = 0;
                                        this.space_menu.open((
                                            crate::computers::LOCAL.to_owned(),
                                            space_id.clone(),
                                            event.position,
                                        ));
                                        cx.notify();
                                    }),
                                )
                            })
                            .child(popover::picker_icon_slot(art))
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            // Disconnected glyph, not the word (user request).
                            .when(offline, |el| {
                                el.child(
                                    icon(icons::WIFI_OFF)
                                        .size(px(12.0))
                                        .flex_none()
                                        .text_color(theme.warning.opacity(0.8)),
                                )
                            })
                            // No check glyph — the selected row's glass plate
                            // is the selection signal.
                        },
                    )),
            ))
            .children(scrollbar);

        popover::popover_card(theme)
            // Project filter card.
            .w(px(200.0))
            .track_focus(&focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                this.spaces_menu_key(event, cx)
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.close_spaces_menu(cx);
            }))
            .flex()
            .flex_col()
            .child(popover::search_input_frame(
                theme,
                search.into_any_element(),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    // Same 2px rhythm as the composer project menu.
                    .gap(px(2.0))
                    .child(list)
                    // "New project" is a pinned action row under the list
                    // (the chat composer's project menu treatment) —
                    // scrolling must never carry it away, and its nav index
                    // (`add_index`) keeps it LAST.
                    .child(popover::picker_divider())
                    .child(
                        popover::picker_row(
                            theme,
                            false,
                            active == add_index,
                            "spaces-menu-add".to_string(),
                        )
                        .id("spaces-menu-add")
                        .min_h(px(SPACES_MENU_ROW_HEIGHT))
                        .py(px(0.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.activate_spaces_menu_row(SpacesMenuRow::AddSpace, cx);
                        }))
                        .child(popover::picker_icon_slot(
                            icon(icons::PLUS)
                                .size(px(12.0))
                                .text_color(theme.text_muted)
                                .into_any_element(),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(SharedString::from("New project")),
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_sidebar_show_more(
        &self,
        key: String,
        expanded: bool,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = format!("sidebar-show-more:{key}");
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .role(gpui::Role::Button)
            .tab_index(0)
            .flex_none()
            .w_full()
            .h(px(SHOW_MORE_THREADS_HEIGHT))
            .flex()
            .items_center()
            // Lines up with the thread titles above it.
            .pl(px(Theme::SPACE_SM))
            .rounded(px(7.))
            .text_size(crate::typography::text_sm())
            .text_color(theme.text_muted)
            .hover(|el| el.bg(theme.glass_hover()).text_color(theme.text))
            .cursor_pointer()
            .child(if expanded { "Show less" } else { "Show more" })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if expanded {
                    this.sidebar_threads_expanded.remove(&key);
                } else {
                    this.sidebar_threads_expanded.insert(key.clone());
                }
                // Revealing or hiding the tail doesn't move the rows above it.
                this.clear_sidebar_resorts();
                cx.notify();
            }))
            .into_any_element()
    }

    /// The pin order a pinned row's drag froze, while that drag lasts in
    /// the same filter and profile.
    fn frozen_sidebar_pins(
        &self,
        on: &RowComputer,
        cx: &App,
    ) -> Option<std::sync::Arc<Vec<String>>> {
        let profile_key = self.active_sidebar_pin_profile_key(on, cx);
        self.pinned_session_drag
            .as_ref()
            .filter(|drag| {
                drag.filter == self.settings.space_filter
                    && profile_key.as_deref() == Some(&drag.profile_key)
            })
            .map(|drag| drag.visible_ids.clone())
    }

    /// The group a chat's row sits under, as (key, label), when the sidebar
    /// groups by device or by project; `None` in one list.
    pub(super) fn sidebar_group(
        &self,
        state: &AppState,
        chat: &zuse_protocol::Chat,
    ) -> Option<(String, String)> {
        match self.settings.sidebar_organization {
            // Under one heading per computer, a computer's own chats need no
            // second heading naming its device.
            SidebarOrganization::ByDevice
                if !self.computers.remote().is_empty()
                    && state.local_device_id.as_deref() == Some(chat.device_id.as_str()) =>
            {
                None
            }
            SidebarOrganization::ByDevice => Some((
                chat.device_id.clone(),
                state
                    .device_name(&chat.device_id)
                    .unwrap_or("Unknown device")
                    .to_owned(),
            )),
            SidebarOrganization::ByProject => Some(sidebar_project_group(state, chat)),
            SidebarOrganization::InOneList => None,
        }
    }

    /// What the Standard sidebar lists, in order. `shared` is the
    /// multi-computer project layout's collapsed and expanded projects.
    pub(super) fn sidebar_listing(
        &self,
        on: &RowComputer,
        shared: Option<SharedProjectView<'_>>,
        cx: &App,
    ) -> SidebarListing {
        use sidebar_model::Entry;
        let now = Utc::now();
        let sort = self.settings.sidebar_sort;
        let organization = self.settings.sidebar_organization;
        let filter = self.settings.space_filter.clone();
        let pins = self.active_sidebar_pins(on, cx);
        let frozen_pins = self.frozen_sidebar_pins(on, cx);
        let sections = self.active_sidebar_sections(on, cx);
        let cloud_groups = self.cloud_sidebar_groups(cx);
        let state = on.source.read(cx);
        let mut chats = std::collections::HashMap::new();
        let mut entries = Vec::new();
        for (status, chat) in self.computer_sidebar_chats(on, state, now, filter.as_deref(), cx) {
            entries.push(Entry {
                id: RowId::Chat(chat.id.clone()),
                time: sidebar_sort_time(sort, chat),
                status,
                group: self.sidebar_group(state, chat),
            });
            chats.insert(chat.id.clone(), (status, chat.clone()));
        }
        let mut clouds = std::collections::HashMap::new();
        let mut cloud_entries = Vec::new();
        for group in &cloud_groups {
            // A cloud project with no chats to open stays out of the
            // sidebar, like a local project without sessions.
            for row in group
                .rows
                .iter()
                .filter(|row| row.launch().is_some() || self.cloud_row_target(row, cx).is_some())
            {
                cloud_entries.push(Entry {
                    id: row.id.clone(),
                    time: row.sort_time(sort),
                    status: self.cloud_row_status(row, cx),
                    group: group.group.clone(),
                });
                clouds.insert(row.id.clone(), row.clone());
            }
        }
        let drag = self
            .sidebar_session_transfer
            .as_ref()
            .or_else(|| {
                self.sidebar_session_return
                    .as_ref()
                    .map(|ret| &ret.transfer)
            })
            .filter(|drag| drag.payload.computer == on.key)
            .map(|drag| drag.payload.chat_id.clone());
        let mut keep: HashSet<RowId> = self
            .front_thread_on(on, cx)
            .into_iter()
            .chain(drag)
            .chain(
                self.chat_rename
                    .as_ref()
                    .filter(|rename| rename.computer == on.key)
                    .map(|rename| rename.chat_id.clone()),
            )
            .map(RowId::Chat)
            .collect();
        keep.extend(
            clouds
                .values()
                .filter(|row| self.cloud_row_selected(row, cx))
                .map(|row| row.id.clone()),
        );
        let filtered_group = (organization == SidebarOrganization::ByProject)
            .then(|| filtered_project_group(state, filter.as_deref()))
            .flatten();
        let (collapsed, expanded) = match shared {
            Some(view) => (view.collapsed, view.expanded),
            None => (
                &self.sidebar_collapsed_groups,
                &self.sidebar_threads_expanded,
            ),
        };
        let shared_expanded = shared.map(|view| {
            entries
                .iter()
                .chain(&cloud_entries)
                .filter_map(|entry| entry.group.as_ref().map(|(key, _)| key))
                .chain(filtered_group.as_ref().map(|(key, _)| key))
                .filter(|key| {
                    view.expanded.contains(&format!(
                        "shared:{}",
                        self.merged_project_key(state, key, cx)
                    ))
                })
                .cloned()
                .collect::<HashSet<_>>()
        });
        let model = sidebar_model::Model::new(sidebar_model::Input {
            organization,
            chats: entries,
            clouds: cloud_entries,
            pins: &pins,
            frozen_pins: frozen_pins.as_deref().map(Vec::as_slice),
            pinned_open: self.pinned_open,
            sections: &sections,
            collapsed,
            expanded,
            list_limit: self.sidebar_fit.limit(ALL_THREAD_PREVIEW),
            keep: &keep,
            local_device: state.local_device_id.as_deref(),
            filtered_group,
            shared: shared_expanded.as_ref(),
        });
        SidebarListing {
            model,
            chats,
            clouds,
            cloud_groups,
            sections,
        }
    }

    /// Every row a jump or cycle reaches, top to bottom, exactly as the
    /// sidebar draws them.
    pub(super) fn sidebar_visible_order(&self, on: &RowComputer, cx: &App) -> Vec<RowId> {
        if self.sidebar_activity() {
            return self.activity_visible_order(on, cx);
        }
        self.sidebar_listing(on, None, cx).model.navigation()
    }

    /// A device/project group's key in `sidebar_collapsed_groups`.
    pub(super) fn sidebar_group_collapse_key(&self, group: &str) -> String {
        sidebar_model::collapse_key(self.settings.sidebar_organization, group)
    }

    /// Open whatever hides `chat_id`'s sidebar row — the sidebar itself, the
    /// Pinned disclosure, its custom section or project group — so an inline
    /// rename has a row to draw on. Each disclosure opens with its usual
    /// motion. False when the row cannot be shown: archived sessions are not
    /// listed (Settings › Archived sessions keeps them), the project filter
    /// hides it (the filter is the user's to clear), or a synced section
    /// could not be expanded. Either way the sidebar notice says why.
    pub(super) fn reveal_sidebar_chat(
        &mut self,
        on: &RowComputer,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.sidebar_activity() {
            return self.reveal_activity_chat(on, chat_id, cx);
        }
        let (active, archived, quiet) = {
            let state = on.source.read(cx);
            let now = Utc::now();
            let active = self
                .computer_sidebar_chats(on, state, now, self.settings.space_filter.as_deref(), cx)
                .into_iter()
                .find(|(_, chat)| chat.id == chat_id)
                .map(|(_, chat)| chat.clone());
            let archived = state
                .chats
                .iter()
                .any(|chat| chat.id == chat_id && chat.archived);
            // Snoozed and Settled threads have no Standard row to rename on.
            let quiet = state
                .attention_label(chat_id, now)
                .filter(|label| !label.is_empty());
            (active, archived, quiet)
        };
        let Some(chat) = active else {
            let notice = if archived {
                "Unarchive this session to rename it".to_owned()
            } else if let Some(label) = quiet {
                let mut state = label.chars();
                let state = state
                    .next()
                    .map(|first| first.to_lowercase().chain(state).collect::<String>())
                    .unwrap_or_default();
                format!("This session is {state}. Reopen it to rename it")
            } else {
                "Clear the project filter to rename this session".to_owned()
            };
            self.show_notice(crate::toast::ToastKind::Error, notice, cx);
            return false;
        };
        if self.active_sidebar_pins(on, cx).contains(&chat.id) {
            if !self.pinned_open {
                self.pinned_open = true;
                self.queue_sidebar_reveal(on, "pinned");
            }
        } else if let Some(section) = self
            .active_sidebar_sections(on, cx)
            .into_iter()
            .find(|section| section.session_ids.contains(&chat.id))
        {
            if section.collapsed {
                if !self.change_sidebar_section(
                    on,
                    zuse_protocol::SidebarSectionChange::Collapse {
                        id: section.id.clone(),
                        collapsed: false,
                    },
                    cx,
                ) {
                    return false;
                }
                self.queue_sidebar_reveal(on, &format!("custom:{}", section.id));
            }
        } else if let Some((group, _)) = self.sidebar_group(on.source.read(cx), &chat) {
            let collapse_key = self.sidebar_group_collapse_key(&group);
            if self.sidebar_collapsed_groups.remove(&collapse_key) {
                self.queue_sidebar_reveal(on, &format!("group:{collapse_key}"));
            }
        }
        if self.settings.sidebar_collapsed {
            self.toggle_sidebar(cx);
        }
        cx.notify();
        true
    }

    /// Mark a disclosure opened for a reveal: its motion starts on the next
    /// render, where the body height is known. Like a header click, it
    /// replaces the resort glide for this movement.
    fn queue_sidebar_reveal(&mut self, on: &RowComputer, key: &str) {
        self.sidebar_reveal_motions.insert(key.to_owned());
        self.clear_sidebar_resort(&on.key);
    }

    /// Start a revealed disclosure's opening motion now that its height is
    /// known.
    pub(super) fn begin_queued_sidebar_reveal(&mut self, key: &str, open: bool, body_height: f32) {
        if open && self.sidebar_reveal_motions.remove(key) {
            self.begin_sidebar_disclosure_motion(key, 0.0, body_height);
        }
    }

    /// Shared metadata and visibility settings for active and archived sessions.
    pub(super) fn sidebar_chat_data(
        &self,
        on: &RowComputer,
        status: ChatIndicator,
        chat: zuse_protocol::Chat,
        state: &AppState,
    ) -> ActiveChatRow {
        // Line 1 is "project @ device"; project-less
        // sessions name only their device — no project, no folder.
        let space = state.space_for_chat(&chat);
        let project = match (space, chat.space_id.as_deref()) {
            (Some(space), _) => Some(space.display_name().to_string()),
            (None, None) => None,
            (None, Some(_)) => Some("?".to_string()),
        };
        let device = state
            .device_name(&chat.device_id)
            .unwrap_or("Unknown device")
            .to_string();
        // Unknown device → no fragment, same as the archived list. This
        // device's sessions name only their project.
        let local = state.local_device_id.as_deref() == Some(chat.device_id.as_str());
        let folder = match (project, state.device_name(&chat.device_id)) {
            // Its computer's own chat, in a list holding several computers.
            (Some(project), _) if local && on.name.is_some() => {
                format!("{project} @ {}", on.name.as_deref().unwrap_or(""))
            }
            (None, _) if local && on.name.is_some() => on.name.clone().unwrap_or_default(),
            (Some(project), Some(_)) if local => project,
            (Some(project), Some(_)) => format!("{project} @ {device}"),
            (Some(project), None) => project,
            (None, Some(_)) => device.clone(),
            (None, None) => String::new(),
        };
        // The branch shows whenever the engine has stamped one —
        // main-checkout sessions included, not just worktrees.
        let branch = crate::change_requests::conversation_branch(&chat, &state.spaces)
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(str::to_string)
            .filter(|_| self.settings.sidebar_show_branch);
        let change_request = state
            .change_request_for_chat(&chat)
            .cloned()
            .filter(|_| self.settings.sidebar_show_pull_request);
        ActiveChatRow {
            status,
            chat,
            folder,
            branch,
            change_request,
        }
    }

    pub(super) fn render_active_rows(
        &mut self,
        on: &RowComputer,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> SidebarSessionRows {
        self.render_active_rows_for_computer(on, theme, None, cx)
    }

    pub(super) fn render_active_rows_for_computer(
        &mut self,
        on: &RowComputer,
        theme: &Theme,
        shared_projects: Option<SharedProjectView<'_>>,
        cx: &mut Context<Self>,
    ) -> SidebarSessionRows {
        // Every presentation, including shared project groups, must retire a
        // drag that ended outside a drop target before replacing its row with
        // a spacer. Some presentations bypass render_sidebar_session_items.
        if self.sidebar_session_transfer.as_ref().is_some_and(|drag| {
            !cx.has_active_drag() || !self.sidebar_session_transfer_is_valid(&drag.payload, cx)
        }) {
            self.cancel_sidebar_session_transfer(cx);
        }
        if self.pinned_session_drag.is_some()
            && (!cx.has_active_drag() || !self.pinned_session_drag_is_valid(cx))
        {
            self.cancel_pinned_session_drag(cx);
        }

        if shared_projects.is_none() && self.sidebar_activity() {
            return self.render_activity_rows(on, theme, cx);
        }
        let mut projects = std::collections::HashMap::new();
        let SidebarListing {
            model,
            mut chats,
            clouds,
            cloud_groups,
            sections: custom_sections,
            ..
        } = self.sidebar_listing(on, shared_projects, cx);
        let group_labels = {
            let state = on.source.read(cx);
            state.project_labels(state.cloud_sidebar_projects_slice(cx))
        };
        let organization = self.settings.sidebar_organization;
        let now = Utc::now();
        let filter = self.settings.space_filter.clone();
        let profile_key = self.active_sidebar_pin_profile_key(on, cx);
        let pinned_count = model.pinned.len();
        self.rows_of(&on.key).pinned_heights = model
            .pinned
            .iter()
            .map(|_| {
                sidebar_row_height(
                    self.sidebar_compact_rows(),
                    self.sidebar_project_labels(),
                    false,
                )
            })
            .collect();
        let visible_pinned_ids = std::sync::Arc::new(
            model
                .pinned
                .iter()
                .filter_map(|row| row.id.chat().map(str::to_owned))
                .collect::<Vec<_>>(),
        );
        let custom_count = custom_sections.len();

        // Pinned, then the user's sections, then the groups, as the model
        // orders them.
        struct Part<'m> {
            drag_group: String,
            pinned: bool,
            section: Option<usize>,
            group: Option<&'m sidebar_model::Group>,
            rows: &'m [sidebar_model::Row],
        }
        let mut parts = Vec::new();
        if pinned_count > 0 {
            parts.push(Part {
                drag_group: "pinned".into(),
                pinned: true,
                section: None,
                group: None,
                rows: &model.pinned,
            });
        }
        for (index, section) in model.sections.iter().enumerate() {
            parts.push(Part {
                drag_group: format!("regular:section:{}", section.id),
                pinned: false,
                section: Some(index),
                group: None,
                rows: &section.rows,
            });
        }
        for group in &model.groups {
            parts.push(Part {
                drag_group: group
                    .name()
                    .map_or_else(|| "regular".into(), |key| format!("regular:{key}")),
                pinned: false,
                section: None,
                group: Some(group),
                rows: &group.rows,
            });
        }

        let returning = self.sidebar_session_transfer.is_none();
        let (flat_compact, nested_compact) = (
            self.sidebar_row_compact(false),
            self.sidebar_row_compact(true),
        );
        let project_labels = self.sidebar_project_labels();
        let transfer = self.sidebar_session_transfer.as_mut().or_else(|| {
            self.sidebar_session_return
                .as_mut()
                .map(|state| &mut state.transfer)
        });
        if let Some(drag) = transfer.filter(|drag| drag.payload.computer == on.key) {
            let dragged = RowId::Chat(drag.payload.chat_id.clone());
            for part in &parts {
                // Drag indices count a group's local chats only.
                let Some(index) = part
                    .rows
                    .iter()
                    .filter(|row| row.id.chat().is_some())
                    .position(|row| row.id == dragged)
                else {
                    continue;
                };
                drag.source_group = part.drag_group.clone();
                drag.source_index = index;
                let nested = part.group.is_some_and(|group| group.key.is_some())
                    && organization != SidebarOrganization::InOneList;
                let compact = if nested { nested_compact } else { flat_compact };
                drag.row_height = sidebar_row_height(compact, project_labels, nested);
                // Move the vacant slot to the destination instead of keeping two
                // holes. Sample layout and paint with the same reversible easing.
                let collapse = !returning
                    && drag
                        .preview
                        .as_ref()
                        .is_some_and(|gap| gap.group != drag.source_group);
                let target = if collapse {
                    drag.row_height
                        + if part.rows.len() > 1 {
                            SIDEBAR_LIST_GAP
                        } else {
                            0.0
                        }
                } else {
                    0.0
                };
                drag.source_collapse.retarget(target);
                let removed = if self.reduced_motion {
                    target
                } else {
                    drag.source_collapse.current()
                };
                if let Some(gap) = drag.preview.as_mut() {
                    let origin = f32::from(
                        drag.origin.get().y
                            - self.sidebar_scroll.bounds().top()
                            - self.sidebar_scroll.offset().y,
                    );
                    if gap.group != drag.source_group && gap.top > origin {
                        gap.top -= removed - drag.collapsed_height;
                    }
                }
                drag.collapsed_height = removed;
                let destination = drag
                    .preview
                    .as_ref()
                    .filter(|gap| !returning && gap.group != drag.source_group)
                    .map(|gap| gap.group.clone());
                if let Some(group) = &destination {
                    drag.section_gaps
                        .entry(group.clone())
                        .or_insert_with(|| SidebarSessionSlide {
                            from: 0.0,
                            to: 0.0,
                            epoch: 0,
                            started: std::time::Instant::now(),
                        });
                }
                for (group, gap) in &mut drag.section_gaps {
                    gap.retarget(if destination.as_ref() == Some(group) {
                        drag.row_height
                            + if group == "pinned" && pinned_count == 0 {
                                0.0
                            } else {
                                SIDEBAR_LIST_GAP
                            }
                    } else {
                        0.0
                    });
                }
                break;
            }
        }

        // Only the window's chat in front reads as selected.
        let selected = self.front_thread_on(on, cx);
        // Re-checked at render so the chips drop the FRAME a popover opens,
        // not on the next modifier event — the jumps are suppressed under it.
        let jump_hints = self.jump_hints && !self.overlay_owns_keyboard(cx);
        let keymap = self.settings.keymap.clone();
        // A chip names the key that opens its row: the model's navigation
        // order, or the slot the multi-computer sidebar handed down.
        let visible_slots: std::collections::HashMap<RowId, usize> = if jump_hints {
            on.slots
                .clone()
                .unwrap_or_else(|| sidebar_model::jump_slots(&model.navigation()))
        } else {
            Default::default()
        };
        let jump_label = |slot: Option<usize>| -> Option<SharedString> {
            let slot = slot?;
            let combo = keymap.get(ShortcutId::JumpSession(slot));
            (jump_hints && slot < JUMP_SLOTS && !combo.is_empty())
                .then(|| badge_combo(combo).into())
        };
        let mut slot = 0usize;
        let mut rendered = Vec::new();
        let mut moving_row = None;
        for part in &parts {
            let pinned_group = part.pinned;
            let drag_group = part.drag_group.clone();
            let group = part.group.and_then(|group| group.key.clone());
            let key = group.as_ref().map(|(key, _)| key.as_str());
            // A project group wears the project icon on its header instead
            // of repeating it on every row.
            let project_group = organization == SidebarOrganization::ByProject
                && part.group.is_some()
                && key.is_some();
            // Rows under a project or device heading share one shape; only
            // project headings carry the avatar and actions.
            let nested_rows = part.group.is_some()
                && key.is_some()
                && (project_group || organization == SidebarOrganization::ByDevice);
            let header_icon_chat = (project_group && self.settings.sidebar_show_project_icon)
                .then(|| {
                    part.rows
                        .iter()
                        .find_map(|row| row.id.chat().map(str::to_owned))
                })
                .flatten();
            let total_rows = part.group.map_or(part.rows.len(), |group| group.total);
            let mut rendered_rows: Vec<SidebarKeyedRow> = Vec::with_capacity(part.rows.len());
            let mut row_ids: Vec<RowId> = Vec::with_capacity(part.rows.len());
            let mut group_index = 0;
            for model_row in part.rows {
                let RowId::Chat(chat_id) = &model_row.id else {
                    let Some(cloud) = clouds.get(&model_row.id) else {
                        continue;
                    };
                    let label = jump_label(visible_slots.get(&model_row.id).copied());
                    if let Some(row) = self.render_cloud_sidebar_row(
                        cloud,
                        model_row.status,
                        label,
                        None,
                        theme,
                        cx,
                    ) {
                        rendered_rows.push(row);
                        row_ids.push(model_row.id.clone());
                    }
                    continue;
                };
                let Some((status, chat)) = chats.remove(chat_id) else {
                    continue;
                };
                let ActiveChatRow {
                    status,
                    chat,
                    folder,
                    branch,
                    change_request,
                } = {
                    let state = on.source.read(cx);
                    self.sidebar_chat_data(on, status, chat, state)
                };
                let time_ago: SharedString =
                    format_time_ago(chat.last_message_at.unwrap_or(chat.created_at), now).into();
                let is_selected = selected.as_deref() == Some(chat.id.as_str());
                // Under a project heading, the card names its branch instead
                // of repeating the project.
                let folder = if project_group {
                    let state = on.source.read(cx);
                    crate::change_requests::conversation_branch(&chat, &state.spaces)
                        .map(str::trim)
                        .filter(|_| self.settings.sidebar_show_branch)
                        .unwrap_or_default()
                        .to_owned()
                } else {
                    folder
                };
                let harness = self
                    .settings
                    .sidebar_show_harness
                    .then(|| chat.config.as_ref().map(crate::pickers::chat_provider))
                    .flatten();
                let height = sidebar_row_height(
                    self.sidebar_row_compact(nested_rows),
                    self.sidebar_project_labels(),
                    nested_rows,
                );
                // Only rows a jump slot can reach wear a chip; row 10 onward
                // keeps its time-ago.
                let jump_label = jump_label(visible_slots.get(&model_row.id).copied());
                let drag = (self.pinned_open || slot >= pinned_count)
                    .then(|| {
                        profile_key.as_ref().map(|profile_key| SidebarSessionDrag {
                            computer: on.key.clone(),
                            chat_id: chat.id.clone(),
                            visible_ids: visible_pinned_ids.clone(),
                            filter: filter.clone(),
                            profile_key: profile_key.clone(),
                        })
                    })
                    .flatten();
                slot += 1;
                let origin = self
                    .sidebar_session_transfer
                    .as_ref()
                    .filter(|drag| drag.payload.chat_id == chat.id)
                    .map(|drag| drag.origin.clone())
                    .or_else(|| {
                        self.sidebar_session_return
                            .as_ref()
                            .filter(|returning| returning.transfer.payload.chat_id == chat.id)
                            .map(|returning| returning.transfer.origin.clone())
                    });
                let is_moving = origin.is_some();
                let removed = self
                    .sidebar_session_transfer
                    .as_ref()
                    .or_else(|| {
                        self.sidebar_session_return
                            .as_ref()
                            .map(|state| &state.transfer)
                    })
                    .filter(|drag| drag.payload.chat_id == chat.id)
                    .map_or(0.0, |drag| drag.collapsed_height);
                let slot_height = height - removed;
                let element = self.render_chat_row(
                    on,
                    chat.id.clone(),
                    transcript::single_line(
                        &chat.title.clone().unwrap_or_else(|| "New session".into()),
                    )
                    .into(),
                    time_ago,
                    folder.into(),
                    branch.map(SharedString::from),
                    change_request,
                    harness,
                    status,
                    on.source.read(cx).background_work_for(&chat.id, now),
                    is_selected,
                    false,
                    is_moving,
                    if is_moving { None } else { drag },
                    jump_label,
                    self.settings.sidebar_show_project_icon && !nested_rows,
                    nested_rows,
                    None,
                    None,
                    None,
                    theme,
                    cx,
                );
                // The source slot shrinks when its vacancy moves across sections.
                // Its zero-height anchor still tracks the live activity position.
                let element = if let Some(origin) = origin {
                    moving_row = Some((element, height));
                    div()
                        .child(div().h(px(slot_height.max(0.0))))
                        .on_children_prepainted(move |bounds, _, _| {
                            if let Some(bounds) = bounds.first() {
                                origin.set(bounds.origin);
                            }
                        })
                        .into_any_element()
                } else {
                    self.render_sidebar_gap_row(element, &chat.id, &drag_group, group_index)
                };
                // The hit region stays at the natural slot while its content slides;
                // preview movement must not move its own insertion thresholds.
                let target_group = drag_group.clone();
                let row_index = group_index;
                let element = div()
                    .id(SharedString::from(format!("session-slot-{}", chat.id)))
                    .debug_selector({
                        let id = chat.id.clone();
                        move || format!("session-slot-{id}")
                    })
                    .h(px(slot_height.max(0.0)))
                    .mb(px(slot_height.min(0.0)))
                    .flex_none()
                    .child(element)
                    .on_drag_move::<SidebarSessionDrag>(cx.listener(
                        move |this, event: &gpui::DragMoveEvent<SidebarSessionDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position)
                                || !this.sidebar_scroll.bounds().contains(&event.event.position)
                            {
                                return;
                            }
                            let scroll_top = -f32::from(this.sidebar_scroll.offset().y);
                            let viewport_top = this.sidebar_scroll.bounds().top();
                            let Some(drag) = this.sidebar_session_transfer.as_mut() else {
                                return;
                            };
                            let after = event.event.position.y >= event.bounds.center().y;
                            let index = row_index + usize::from(after);
                            let mut top = f32::from(
                                if after {
                                    event.bounds.bottom() + px(SIDEBAR_LIST_GAP)
                                } else {
                                    event.bounds.top()
                                } - viewport_top,
                            ) + scroll_top;
                            if drag.source_group == target_group && index > drag.source_index {
                                top -= drag.row_height + SIDEBAR_LIST_GAP - drag.collapsed_height;
                            }
                            drag.preview = Some(SidebarSessionGap {
                                group: target_group.clone(),
                                index,
                                pinned: pinned_group,
                                top,
                            });
                            cx.notify();
                        },
                    ))
                    .into_any_element();
                group_index += 1;
                rendered_rows.push((format!("c:{}", chat.id), slot_height, element));
                row_ids.push(model_row.id.clone());
            }
            if let Some(group) = part.group
                && organization == SidebarOrganization::InOneList
                && group.key.is_none()
            {
                self.sidebar_fit.record(
                    group.rows.len(),
                    group.total,
                    group.toggle.as_ref().is_some_and(|(_, expanded)| *expanded),
                );
            }
            let show_more =
                part.group
                    .and_then(|group| group.toggle.clone())
                    .map(|(key, expanded)| {
                        (
                            format!("more:{key}"),
                            SHOW_MORE_THREADS_HEIGHT,
                            self.render_sidebar_show_more(key, expanded, theme, cx),
                        )
                    });
            if let Some(index) = part.section {
                let section = &custom_sections[index];
                // A section emptied only by snoozed/settled members hides
                // its heading; membership and order stay for their return.
                if rendered_rows.is_empty() && self.section_hidden_by_attention(on, section, cx) {
                    continue;
                }
                rendered.push(self.render_custom_sidebar_section(
                    on,
                    section.clone(),
                    rendered_rows,
                    drag_group,
                    theme,
                    cx,
                ));
                continue;
            }
            rendered_rows.extend(show_more);
            // Two repositories with one name read as `owner/repo`.
            let group = group.map(|(key, label)| {
                let label = group_labels.local.get(&key).cloned().unwrap_or(label);
                (key, label)
            });
            let Some((key, label)) = group else {
                rendered.extend(rendered_rows);
                if !pinned_group {
                    let extra = self.sidebar_transfer_extra_gap(&drag_group);
                    if extra > 0.0 {
                        rendered.push((
                            format!("gap:{drag_group}"),
                            extra - SIDEBAR_LIST_GAP,
                            div()
                                .flex_none()
                                .h(px((extra - SIDEBAR_LIST_GAP).max(0.0)))
                                .mb(px((extra - SIDEBAR_LIST_GAP).min(0.0)))
                                .into_any_element(),
                        ));
                    }
                }
                continue;
            };
            let collapse_key = self.sidebar_group_collapse_key(&key);
            let motion_key = format!("group:{collapse_key}");
            let collapsed = !(shared_projects.is_some() && project_group)
                && self.sidebar_collapsed_groups.contains(&collapse_key);
            let row_count = rendered_rows.len();
            let extra_gap = self.sidebar_transfer_extra_gap(&drag_group);
            let body_height = SIDEBAR_DISCLOSURE_BODY_INSET
                + extra_gap
                + rendered_rows
                    .iter()
                    .map(|(_, height, _)| *height)
                    .sum::<f32>()
                + SIDEBAR_LIST_GAP * row_count.saturating_sub(1) as f32;
            self.begin_queued_sidebar_reveal(&motion_key, !collapsed, body_height);
            // The multi-computer layout draws the rows under its merged
            // project, and its own "Show more".
            let shared_rows = (shared_projects.is_some() && project_group).then(|| {
                row_ids
                    .into_iter()
                    .zip(std::mem::take(&mut rendered_rows))
                    .map(|(id, (_, _, element))| (id, element))
                    .collect::<Vec<_>>()
            });
            let body = div()
                .w_full()
                .flex()
                .flex_col()
                .pt(px(SIDEBAR_DISCLOSURE_BODY_INSET))
                .gap(px(SIDEBAR_LIST_GAP))
                .children(rendered_rows.into_iter().map(|(_, _, row)| row))
                .when(extra_gap > 0.0, |el| {
                    el.child(
                        div()
                            .flex_none()
                            .h(px((extra_gap - SIDEBAR_LIST_GAP).max(0.0)))
                            .mb(px((extra_gap - SIDEBAR_LIST_GAP).min(0.0))),
                    )
                });
            let shared_key = self.merged_project_key(on.source.read(cx), &key, cx);
            let header_collapsed = shared_projects.map_or(collapsed, |groups| {
                groups.collapsed.contains(&format!("shared:{shared_key}"))
            });
            let visible_label: SharedString = label.clone().into();
            let chevron = self.sidebar_disclosure_chevron(&motion_key, !header_collapsed, theme);
            let toggle_key = collapse_key.clone();
            let toggle_motion_key = motion_key.clone();
            // Project groups lead with the repository's 20px avatar; device
            // groups keep the plain disclosure heading.
            let group_icon =
                (project_group && self.settings.sidebar_show_project_icon).then(|| {
                    let space = {
                        let state = on.source.read(cx);
                        header_icon_chat
                            .as_ref()
                            .and_then(|chat_id| state.chats.iter().find(|chat| &chat.id == chat_id))
                            .and_then(|chat| state.space_for_chat(chat))
                            .or_else(|| {
                                state
                                    .spaces
                                    .iter()
                                    .find(|space| zuse_protocol::view::project_key(space) == key)
                            })
                            .cloned()
                    };
                    // Cloud-only projects have no checkout here: their own
                    // repository's artwork, not the project-less tile.
                    let cloud = cloud_groups
                        .iter()
                        .find(|cloud| cloud.group.as_ref().is_some_and(|(id, _)| id == &key))
                        .map(|cloud| cloud.project.clone());
                    let art = match (space, cloud) {
                        (space, Some(project)) if space.is_none() || header_icon_chat.is_none() => {
                            self.cloud_project_artwork(&project, false, cx).1
                        }
                        (space, _) => self.project_artwork(space.as_ref(), false, cx),
                    };
                    div()
                        .size(px(SIDEBAR_PROJECT_AVATAR_SIZE))
                        .flex_none()
                        .child(art)
                        .into_any_element()
                });
            // A real project's heading reveals its actions on hover: the
            // gear opens the project menu (rename, remove) and the pen opens
            // a new chat homed on it — on this device's checkout when it has
            // one (the project picker's local-first order), never silently on
            // a possibly offline machine just because it cloned first. The
            // device chip still switches among the repository's checkouts.
            let group_name = SharedString::from(format!("sidebar-group-hover-{collapse_key}"));
            let group_space = (self.settings.sidebar_organization
                == SidebarOrganization::ByProject)
                .then(|| {
                    let state = on.source.read(cx);
                    state
                        .spaces
                        .iter()
                        .find(|space| zuse_protocol::view::project_key(space) == key)
                        .and_then(|space| {
                            state.project_members(space).first().map(|m| m.id.clone())
                        })
                })
                .flatten();
            let cloud_project = cloud_groups
                .iter()
                .find(|cloud| cloud.group.as_ref().is_some_and(|(id, _)| id == &key))
                .map(|cloud| cloud.project.clone());
            let mut actions = Vec::new();
            if let Some(project) = group_space.clone() {
                actions.push(
                    sidebar_project_action(
                        format!("sidebar-group-settings-{collapse_key}").into(),
                        icons::MORE_HORIZONTAL,
                        "Project settings",
                        theme,
                    )
                    .on_click(cx.listener({
                        let computer = on.key.clone();
                        move |this, event: &gpui::ClickEvent, _, cx| {
                            cx.stop_propagation();
                            let Some(on) = this.row_computer(&computer, cx) else {
                                return;
                            };
                            this.space_menu_active = 0;
                            this.space_menu
                                .open((on.key, project.clone(), event.position()));
                            cx.notify();
                        }
                    }))
                    .into_any_element(),
                );
            } else if cloud_project.is_some() {
                actions.push(
                    sidebar_project_action(
                        format!("sidebar-group-settings-{collapse_key}").into(),
                        icons::MORE_HORIZONTAL,
                        "Cloud settings",
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_settings(SettingsSection::Cloud, cx);
                    }))
                    .into_any_element(),
                );
            }
            if group_space.is_some() || cloud_project.is_some() {
                actions.push(
                    sidebar_project_action(
                        format!("sidebar-group-new-chat-{collapse_key}").into(),
                        icons::PLUS,
                        "New chat in project",
                        theme,
                    )
                    .on_click(cx.listener({
                        let computer = on.key.clone();
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_new_chat_in_project_on(
                                &computer,
                                cloud_project.clone(),
                                group_space.clone(),
                                cx,
                            );
                        }
                    }))
                    .into_any_element(),
                );
            }
            // Device groups take the project heading's shape, led by the
            // kind of machine: the cloud, a remote server, or a computer.
            let device_group = nested_rows && !project_group;
            let header = if project_group {
                sidebar_project_header(
                    theme,
                    group_icon,
                    visible_label,
                    collapsed.then_some(total_rows),
                    actions,
                    chevron,
                    group_name.clone(),
                )
            } else if device_group {
                let glyph = {
                    let state = on.source.read(cx);
                    sidebar_device_glyph(&key, state)
                };
                sidebar_project_header(
                    theme,
                    Some(
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .debug_selector({
                                let key = key.clone();
                                move || format!("sidebar-device-icon-{key}")
                            })
                            .child(icon(glyph).size(px(16.0)).text_color(theme.text_muted))
                            .into_any_element(),
                    ),
                    visible_label,
                    collapsed.then_some(total_rows),
                    Vec::new(),
                    chevron,
                    group_name.clone(),
                )
            } else {
                sidebar_disclosure_header(
                    theme,
                    group_icon,
                    visible_label,
                    collapsed.then_some(total_rows),
                    None,
                    chevron,
                )
            }
            .group(group_name)
            .id(SharedString::from(format!("sidebar-group-{collapse_key}")))
            .when(shared_projects.is_none(), |header| {
                header.on_click(cx.listener(move |this, _, _, cx| {
                    let was_open = !this.sidebar_collapsed_groups.contains(&toggle_key);
                    this.begin_sidebar_disclosure_motion(
                        &toggle_motion_key,
                        if was_open { body_height } else { 0.0 },
                        if was_open { 0.0 } else { body_height },
                    );
                    if was_open {
                        this.sidebar_collapsed_groups.insert(toggle_key.clone());
                    } else {
                        this.sidebar_collapsed_groups.remove(&toggle_key);
                    }
                    cx.notify();
                }))
            });
            if shared_projects.is_some() && project_group {
                projects.insert(
                    format!("g:{collapse_key}"),
                    SharedProjectRows {
                        key: shared_key,
                        title: label.clone(),
                        header: header.into_any_element(),
                        rows: shared_rows.unwrap_or_default(),
                    },
                );
                rendered.push((
                    format!("g:{collapse_key}"),
                    body_height,
                    body.into_any_element(),
                ));
                continue;
            }
            let body = self.render_sidebar_disclosure_body(
                &motion_key,
                !collapsed,
                body_height,
                body.into_any_element(),
            );
            // Projects and devices stack as a compact list under their
            // heading; other groups keep the section rhythm.
            let section_gap = if project_group || device_group {
                SIDEBAR_PROJECT_GAP
            } else {
                SIDEBAR_SECTION_GAP
            };
            let height = section_gap
                + SIDEBAR_DISCLOSURE_HEADER_HEIGHT
                + if collapsed { 0.0 } else { body_height };
            let element = div()
                .w_full()
                .flex()
                .flex_col()
                .pt(px(section_gap))
                .child(header)
                .child(body)
                .into_any_element();
            rendered.push((format!("g:{collapse_key}"), height, element));
        }
        SidebarSessionRows {
            projects,
            custom_count,
            rows: rendered,
            pinned_count,
            moving_row,
            model,
        }
    }

    /// The Pinned heading over `lists`, one per computer with pins.
    /// `body_height` covers the inset, every row and the gaps between them.
    pub(super) fn render_pinned_section(
        &mut self,
        lists: Vec<AnyElement>,
        row_count: usize,
        body_height: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.pinned_open;
        self.begin_queued_sidebar_reveal("pinned", open, body_height);
        let count = (!open).then_some(row_count);
        let chevron = self.sidebar_disclosure_chevron("pinned", open, theme);
        let header = sidebar_disclosure_header(theme, None, "Pinned".into(), count, None, chevron)
            .id("pinned-toggle")
            .debug_selector(|| "pinned-toggle".into())
            .on_drag_move::<SidebarSessionDrag>(cx.listener(
                |this, event: &gpui::DragMoveEvent<SidebarSessionDrag>, _, _| {
                    if !event.bounds.contains(&event.event.position)
                        || !this.sidebar_scroll.bounds().contains(&event.event.position)
                    {
                        return;
                    }
                    let top = f32::from(event.bounds.bottom() - this.sidebar_scroll.bounds().top())
                        + SIDEBAR_DISCLOSURE_BODY_INSET
                        - f32::from(this.sidebar_scroll.offset().y);
                    if let Some(drag) = this.sidebar_session_transfer.as_mut() {
                        drag.preview = Some(SidebarSessionGap {
                            group: "pinned".into(),
                            index: 0,
                            pinned: true,
                            top,
                        });
                    }
                },
            ))
            .on_drop::<SidebarSessionDrag>(cx.listener(
                |this, payload: &SidebarSessionDrag, _, cx| {
                    // Computers share this heading; a row pins on its own.
                    this.on_row_computer(&payload.computer, cx, |this, on, cx| {
                        this.finish_sidebar_session_transfer(
                            on,
                            payload,
                            SidebarSessionDrop::Pinned(0),
                            cx,
                        )
                    });
                },
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                let was_open = this.pinned_open;
                this.cancel_pinned_session_drag(cx);
                this.begin_sidebar_disclosure_motion(
                    "pinned",
                    if was_open { body_height } else { 0.0 },
                    if was_open { 0.0 } else { body_height },
                );
                this.pinned_open = !was_open;
                // The disclosure owns this movement; avoid a second FLIP
                // animation on the regular sessions below it.
                this.clear_sidebar_resorts();
                cx.notify();
            }));
        let content = div()
            .pt(px(SIDEBAR_DISCLOSURE_BODY_INSET))
            .flex()
            .flex_col()
            .gap(px(SIDEBAR_LIST_GAP))
            .children(lists)
            .into_any_element();
        let body = self.render_sidebar_disclosure_body("pinned", open, body_height, content);
        div()
            .id("sidebar-pinned-section")
            .debug_selector(|| "sidebar-pinned-section".into())
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }

    // ---- add-space flow ----

    pub(super) fn open_add_space_on_device(&mut self, device_id: &str, cx: &mut Context<Self>) {
        self.open_project_setup(Some(device_id.to_owned()), cx);
    }

    pub(super) fn open_add_space(&mut self, cx: &mut Context<Self>) {
        self.open_project_setup(None, cx);
    }

    pub(super) fn open_add_space_browser(&mut self, cx: &mut Context<Self>) {
        self.release_home_folder_search(cx);
        self.command_palette = None;
        self.project_crumb_menu = popover::Popup::default();
        // "PaletteSearch" context: navigation keys stay unbound so ↑↓/←/→/⏎
        // bubble to the palette frame (`add_space_key`) instead of moving the
        // text caret — Enter and ⌘Enter are both handled there.
        let search =
            cx.new(|cx| ComposerInput::with_context("Search devices…", "PaletteSearch", cx));
        let search_events = cx.subscribe(&search, |this: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                // Typing `/` after a query that names a folder descends into
                // it — the query reads as a path segment, so the slash IS the
                // pick (shell-style). Otherwise the slash stays in the query
                // (it matches nothing, which is honest feedback).
                if this.add_space_slash_descend(cx) {
                    return;
                }
                if let Some(flow) = this.add_space.as_mut() {
                    flow.active = 0;
                    flow.list_scroll.set_offset(gpui::Point::default());
                }
                this.search_home_folders(cx);
                cx.notify();
            }
        });
        self.add_space = Some(AddSpaceFlow {
            step: ProjectStep::Devices,
            location: None,
            device: None,
            owner: None,
            search,
            browser: Loadable::Idle,
            drives: Loadable::Idle,
            browser_path: None,
            home: None,
            browser_repo: false,
            active: 0,
            submit_busy: false,
            error: None,
            new_folder: None,
            focus: cx.focus_handle(),
            list_scroll: gpui::ScrollHandle::new(),
            crumb_scroll: gpui::ScrollHandle::new(),
            crumb_key: String::new(),
            focus_pending: true,
            load_task: None,
            drives_task: None,
            submit_task: None,
            home_search: HomeFolderSearch::default(),
            _search_events: search_events,
        });
        cx.notify();
    }

    /// Close the new-project picker, releasing the host's home index.
    pub(super) fn close_add_space(&mut self, cx: &mut Context<Self>) {
        self.release_home_folder_search(cx);
        if let Some(setup) = self.project_parent_setup.take() {
            self.resume_project_setup(setup, cx);
            return;
        }
        self.project_setup = None;
        self.add_space = None;
        cx.notify();
    }

    /// Whether the picker browses the Home location, where the query also
    /// searches every folder under home.
    fn add_space_in_home(&self) -> bool {
        self.add_space.as_ref().is_some_and(|flow| {
            flow.step == ProjectStep::Folders
                && flow
                    .location
                    .as_ref()
                    .is_some_and(|(_, path)| path.is_none())
        })
    }

    /// Look the query up under the device's home. The first call in Home
    /// also starts the host's index, so the first real query is fast.
    fn search_home_folders(&mut self, cx: &mut Context<Self>) {
        let in_home = self.add_space_in_home();
        let engine = self.project_owner().read(cx).engine().cloned();
        let local = self.project_owner().read(cx).local_device_id.clone();
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        let query = flow.search.read(cx).text().trim().to_owned();
        let device_id = flow.device.as_ref().map(|d| d.id.clone());
        let search = &mut flow.home_search;
        search.generation += 1;
        search.loading = false;
        search.indexing = false;
        search.task = None;
        search.results.clear();
        let Some(engine) = engine.filter(|_| in_home && !search.unsupported) else {
            return;
        };
        if !search.started {
            // Its own task: typing must not cancel it.
            search.started = true;
            search.warm_task = Some(request_home_folders(
                engine.clone(),
                device_id.clone(),
                local.clone(),
                String::new(),
                None,
                cx,
            ));
        }
        if query.chars().count() < HOME_FOLDER_MIN_QUERY_CHARS
            || crate::pickers::is_typed_path(&query)
        {
            return;
        }
        search.loading = true;
        let generation = Some(search.generation);
        search.task = Some(request_home_folders(
            engine, device_id, local, query, generation, cx,
        ));
    }

    /// Tell the host the picker is done with its home index (it stays when a
    /// projectless chat warmed it).
    fn release_home_folder_search(&mut self, cx: &mut Context<Self>) {
        let engine = self.project_owner().read(cx).engine().cloned();
        let local = self.project_owner().read(cx).local_device_id.clone();
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        let search = std::mem::take(&mut flow.home_search);
        flow.home_search.unsupported = search.unsupported;
        let (true, Some(engine)) = (search.started, engine) else {
            return;
        };
        let mut params = serde_json::Map::new();
        add_space_target(
            &mut params,
            flow.device.as_ref().map(|d| d.id.as_str()),
            local.as_deref(),
        );
        cx.spawn(async move |_, _| {
            if let Err(error) = engine
                .client()
                .call(
                    methods::RELEASE_HOME_FOLDER_SEARCH,
                    serde_json::Value::Object(params),
                )
                .await
            {
                tracing::debug!(%error, "home folder search release failed");
            }
        })
        .detach();
    }

    /// Selecting a device advances to its locations.
    pub(super) fn add_space_pick_device(&mut self, device: Device, cx: &mut Context<Self>) {
        let owner = self.project_owner_for(&device.id, cx);
        let owner = (owner != self.state).then_some(owner);
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.focus_pending = true;
        flow.step = ProjectStep::Locations;
        flow.location = None;
        flow.load_task = None;
        flow.drives_task = None;
        flow.list_scroll.set_offset(gpui::Point::default());
        flow.owner = owner;
        flow.device = Some(device);
        flow.browser = Loadable::Idle;
        flow.drives = Loadable::Idle;
        flow.browser_path = None;
        flow.home = None;
        flow.browser_repo = false;
        flow.active = 0;
        flow.error = None;
        flow.new_folder = None;
        let search = flow.search.clone();
        search.update(cx, |input, cx| {
            input.set_placeholder("Search locations…", cx);
            input.set_text("", cx);
        });
        self.load_space_drives(cx);
        cx.notify();
    }

    pub(super) fn add_space_goto_location(
        &mut self,
        name: String,
        path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if path.is_some() {
            self.release_home_folder_search(cx);
        }
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.focus_pending = true;
        flow.step = ProjectStep::Folders;
        flow.location = Some((name, path.clone()));
        flow.browser_repo = false;
        flow.new_folder = None;
        let search = flow.search.clone();
        search.update(cx, |input, cx| {
            input.set_placeholder("Search folders…", cx);
            input.set_text("", cx);
        });
        self.load_space_folders(path, cx);
        // Entering Home starts the host's index (an empty query only warms).
        self.search_home_folders(cx);
    }

    fn add_space_back_to(&mut self, step: ProjectStep, cx: &mut Context<Self>) {
        if step == ProjectStep::Devices && self.project_parent_setup.is_some() {
            self.close_add_space(cx);
            return;
        }
        self.release_home_folder_search(cx);
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.focus_pending = true;
        flow.step = step;
        flow.load_task = None;
        flow.browser = Loadable::Idle;
        flow.browser_path = None;
        flow.location = None;
        flow.browser_repo = false;
        flow.active = 0;
        flow.error = None;
        flow.new_folder = None;
        flow.list_scroll.set_offset(gpui::Point::default());
        if step == ProjectStep::Devices {
            flow.drives_task = None;
            flow.owner = None;
            flow.device = None;
            flow.drives = Loadable::Idle;
            flow.home = None;
        }
        let search = flow.search.clone();
        search.update(cx, |input, cx| {
            input.set_placeholder(
                if step == ProjectStep::Devices {
                    "Search devices…"
                } else {
                    "Search locations…"
                },
                cx,
            );
            input.set_text("", cx);
        });
        cx.notify();
    }

    fn add_space_devices(&self, cx: &App) -> Vec<Device> {
        let Some(flow) = &self.add_space else {
            return Vec::new();
        };
        let mut devices = self.state.read(cx).devices.clone();
        for (_, device) in self.project_other_computers(cx) {
            if !devices.iter().any(|known| known.id == device.id) {
                devices.push(device);
            }
        }
        let names: Vec<_> = devices.iter().map(|d| d.name.as_str()).collect();
        popover::filter_indices(flow.search.read(cx).text(), &names)
            .into_iter()
            .map(|ix| devices[ix].clone())
            .collect()
    }

    fn add_space_locations(&self, cx: &App) -> Vec<(String, Option<String>)> {
        let Some(flow) = &self.add_space else {
            return Vec::new();
        };
        let locations: Vec<_> = std::iter::once(("Home".to_string(), None))
            .chain(
                flow.drives
                    .ready()
                    .into_iter()
                    .flatten()
                    .map(|d| (d.name.clone(), Some(d.path.clone()))),
            )
            .collect();
        let names: Vec<_> = locations.iter().map(|(name, _)| name.as_str()).collect();
        popover::filter_indices(flow.search.read(cx).text(), &names)
            .into_iter()
            .map(|ix| locations[ix].clone())
            .collect()
    }

    /// ListDrives on the flow's device (relay-forwarded when remote).
    /// Failures stay silent — the section just shows Home; the folder
    /// browser's own error row already covers "device didn't respond".
    fn load_space_drives(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.project_owner().read(cx).engine().cloned() else {
            return;
        };
        let local = self.project_owner().read(cx).local_device_id.clone();
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        let device_id = flow.device.as_ref().map(|d| d.id.clone());
        flow.drives = Loadable::Loading;
        flow.drives_task = Some(cx.spawn(async move |this, cx| {
            let mut params = serde_json::Map::new();
            // Only target remote devices — local calls skip the relay.
            if let (Some(target), local) = (&device_id, &local)
                && local.as_deref() != Some(target.as_str())
            {
                params.insert(
                    "targetDeviceId".into(),
                    serde_json::Value::String(target.clone()),
                );
            }
            let result = engine
                .client()
                .call(methods::LIST_DRIVES, serde_json::Value::Object(params))
                .await;
            this.update(cx, |shell, cx| {
                if let Some(flow) = shell.add_space.as_mut() {
                    flow.drives = match result {
                        Ok(value) => match serde_json::from_value::<DriveListing>(value) {
                            Ok(listing) => Loadable::Ready(listing.drives),
                            Err(err) => Loadable::Error(err.to_string()),
                        },
                        Err(err) => Loadable::Error(err.to_string()),
                    };
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The current listing's folder rows filtered by the search query
    /// (prefix matches first — `popover::filter_indices`).
    fn add_space_filtered(&self, cx: &App) -> Vec<zuse_protocol::FolderEntry> {
        let Some(flow) = self.add_space.as_ref() else {
            return Vec::new();
        };
        if flow.step != ProjectStep::Folders {
            return Vec::new();
        }
        let Some(listing) = flow.browser.ready() else {
            return Vec::new();
        };
        let dirs = browser_rows(listing);
        let query = flow.search.read(cx).text().to_string();
        let names: Vec<&str> = dirs.iter().map(|e| e.name.as_str()).collect();
        popover::filter_indices(&query, &names)
            .into_iter()
            .map(|ix| dirs[ix].clone())
            .collect()
    }

    /// The Folders step's rows: the open folder's matching subfolders, then
    /// matches from anywhere under home not already listed.
    fn add_space_folder_rows(&self, cx: &App) -> Vec<FolderRow> {
        let local = self.add_space_filtered(cx);
        let Some(flow) = self.add_space.as_ref() else {
            return Vec::new();
        };
        let open = flow.browser.ready().map(|listing| listing.path.as_str());
        let listed: HashSet<String> = open
            .map(|open| {
                local
                    .iter()
                    .map(|entry| crate::pickers::child_path(open, &entry.name))
                    .chain(std::iter::once(open.to_owned()))
                    .map(|path| folder_path_key(&path))
                    .collect()
            })
            .unwrap_or_default();
        let home = if self.add_space_in_home() {
            flow.home_search.results.as_slice()
        } else {
            &[]
        };
        local
            .into_iter()
            .map(FolderRow::Local)
            .chain(
                home.iter()
                    .filter(|found| !listed.contains(&folder_path_key(&found.path)))
                    .cloned()
                    .map(FolderRow::Home),
            )
            .collect()
    }

    /// Descend into the highlighted (filtered) folder; clears the query.
    /// A path-shaped query with no matching rows browses the typed path
    /// instead — `/disk2⏎` must work, not sit on "No folders match" (an
    /// absolute query can never match a folder name anyway).
    fn add_space_open_active(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = self.add_space.as_ref() else {
            return;
        };
        match flow.step {
            ProjectStep::Devices => {
                if let Some(device) = self.add_space_devices(cx).get(flow.active).cloned() {
                    self.add_space_pick_device(device, cx);
                }
                return;
            }
            ProjectStep::Locations => {
                if let Some((name, path)) = self.add_space_locations(cx).get(flow.active).cloned() {
                    self.add_space_goto_location(name, path, cx);
                }
                return;
            }
            ProjectStep::Folders => {}
        }
        let rows = self.add_space_folder_rows(cx);
        let Some(flow) = self.add_space.as_ref() else {
            return;
        };
        if rows.is_empty() {
            let text = flow.search.read(cx).text().to_string();
            if let Some(target) = crate::pickers::typed_path_target(&text, flow.home.as_deref()) {
                self.add_space_descend(target, false, cx);
            }
            return;
        }
        let entry = match rows.get(flow.active) {
            Some(FolderRow::Local(entry)) => entry,
            Some(FolderRow::Home(found)) => {
                let (path, is_repo) = (found.path.clone(), found.is_repo);
                self.add_space_descend(path, is_repo, cx);
                return;
            }
            None => return,
        };
        let Some(listing) = flow.browser.ready() else {
            return;
        };
        let full = crate::pickers::child_path(&listing.path, &entry.name);
        let is_repo = entry.is_repo;
        let search = flow.search.clone();
        if let Some(flow) = self.add_space.as_mut() {
            flow.browser_repo = is_repo;
        }
        search.update(cx, |input, cx| input.set_text("", cx));
        self.load_space_folders(Some(full), cx);
    }

    /// Slash-descend: when the query ends in `/` and the part before it names
    /// a folder of the current listing (exact name — matching casing wins
    /// over a case-colliding sibling — else a unique prefix), descend into it
    /// as though it were picked. Returns whether it fired —
    /// descending clears the query, so the caller must not keep acting on the
    /// old text.
    fn add_space_slash_descend(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .add_space
            .as_ref()
            .is_none_or(|f| f.step != ProjectStep::Folders)
        {
            return false;
        }
        // A typed PATH jump: an absolute (`/disk2/`), drive-rooted (`D:\x\`)
        // or home-relative (`~/x/`) query browses that path directly — mounts
        // at unconventional roots (and anywhere else) are reachable without a
        // Locations row. Same trailing-separator trigger as the folder-name
        // descend below.
        {
            let Some(flow) = self.add_space.as_ref() else {
                return false;
            };
            let text = flow.search.read(cx).text().to_string();
            if crate::pickers::is_typed_path(&text) && text.ends_with(['/', '\\']) {
                let target = crate::pickers::typed_path_target(&text, flow.home.as_deref());
                let Some(target) = target else {
                    // Path-shaped but unresolvable (`~/…` before home is
                    // known) — leave the query alone.
                    return false;
                };
                self.add_space_descend(target, false, cx);
                return true;
            }
        }
        let target = {
            let Some(flow) = self.add_space.as_ref() else {
                return false;
            };
            let text = flow.search.read(cx).text().to_string();
            let Some(query) = text.strip_suffix('/') else {
                return false;
            };
            if query.is_empty() || query.contains('/') {
                return false;
            }
            let Some(listing) = flow.browser.ready() else {
                return false;
            };
            let dirs = browser_rows(listing);
            let names: Vec<&str> = dirs.iter().map(|e| e.name.as_str()).collect();
            crate::pickers::segment_target(&names, query).map(|ix| {
                (
                    crate::pickers::child_path(&listing.path, &dirs[ix].name),
                    dirs[ix].is_repo,
                )
            })
        };
        let Some((full, is_repo)) = target else {
            return false;
        };
        self.add_space_descend(full, is_repo, cx);
        true
    }

    /// The tab-completion target: the highlighted row when the query prefixes
    /// its name, else the first prefix match (filtering ranks those first).
    /// `(full name, remaining suffix)`; `None` on an empty query or when the
    /// match is already complete.
    fn add_space_completion(&self, cx: &App) -> Option<(String, String)> {
        let flow = self.add_space.as_ref()?;
        let query = flow.search.read(cx).text().to_string();
        if query.is_empty() {
            return None;
        }
        let rows = self.add_space_filtered(cx);
        let entry = rows
            .get(flow.active)
            .filter(|e| completion_prefix_len(&e.name, &query).is_some())
            .or_else(|| {
                rows.iter()
                    .find(|e| completion_prefix_len(&e.name, &query).is_some())
            })?;
        let len = completion_prefix_len(&entry.name, &query)?;
        if len >= entry.name.len() {
            return None;
        }
        Some((entry.name.clone(), entry.name[len..].to_string()))
    }

    /// ⇥: accept the completion — the query becomes the full folder name
    /// (the ghost the input was previewing). Descending stays on `/`/⏎.
    fn add_space_accept_completion(&mut self, cx: &mut Context<Self>) {
        let Some((name, _)) = self.add_space_completion(cx) else {
            return;
        };
        if let Some(flow) = self.add_space.as_ref() {
            let search = flow.search.clone();
            search.update(cx, |input, cx| input.set_text(name, cx));
        }
    }

    /// Descend into a specific folder row (mouse path); clears the query.
    fn add_space_descend(&mut self, full: String, is_repo: bool, cx: &mut Context<Self>) {
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.browser_repo = is_repo;
        flow.new_folder = None;
        let search = flow.search.clone();
        search.update(cx, |input, cx| input.set_text("", cx));
        self.load_space_folders(Some(full), cx);
    }

    pub(super) fn start_add_space_new_folder(&mut self, cx: &mut Context<Self>) {
        let can_open = self
            .add_space
            .as_ref()
            .is_some_and(|flow| flow.step == ProjectStep::Folders && flow.browser.ready().is_some());
        if !can_open {
            return;
        }
        let input = cx.new(|cx| {
            ComposerInput::with_context("New folder name", "ProjectForm", cx).with_single_line()
        });
        let events = cx.subscribe(&input, |this: &mut Shell, _, event, cx| match event {
            ComposerInputEvent::Edited => {
                if let Some(draft) = this.add_space.as_mut().and_then(|f| f.new_folder.as_mut()) {
                    draft.error = None;
                }
                cx.notify();
            }
            ComposerInputEvent::Submitted => {
                this.submit_add_space_new_folder(cx);
            }
            _ => {}
        });
        if let Some(flow) = self.add_space.as_mut() {
            flow.new_folder = Some(NewFolderDraft {
                input,
                busy: false,
                error: None,
                focus_pending: true,
                task: None,
                _events: events,
            });
        }
        cx.notify();
    }

    pub(super) fn cancel_add_space_new_folder(&mut self, cx: &mut Context<Self>) {
        if let Some(flow) = self.add_space.as_mut() {
            flow.new_folder = None;
            flow.focus_pending = true;
        }
        cx.notify();
    }

    pub(super) fn submit_add_space_new_folder(&mut self, cx: &mut Context<Self>) {
        let engine = self.project_owner().read(cx).engine().cloned();
        let local = self.project_owner().read(cx).local_device_id.clone();
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        let Some(parent) = flow.browser.ready().map(|listing| listing.path.clone()) else {
            return;
        };
        let device_id = flow.device.as_ref().map(|d| d.id.clone());
        let Some(draft) = flow.new_folder.as_mut() else {
            return;
        };
        if draft.busy {
            return;
        }
        let name = draft.input.read(cx).text().trim().to_owned();
        if name.is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
            draft.error = Some("Enter a folder name without slashes.".into());
            cx.notify();
            return;
        }
        let Some(engine) = engine else {
            draft.error = Some("Device is not connected".into());
            cx.notify();
            return;
        };
        draft.busy = true;
        draft.error = None;
        let mut params = serde_json::Map::new();
        params.insert("parent".into(), serde_json::Value::String(parent));
        params.insert("name".into(), serde_json::Value::String(name));
        add_space_target(&mut params, device_id.as_deref(), local.as_deref());
        draft.task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::CREATE_FOLDER, serde_json::Value::Object(params))
                .await;
            this.update(cx, |shell, cx| {
                match result {
                    Ok(value) => {
                        if let Some(path) = value.get("path").and_then(|v| v.as_str()) {
                            if shell
                                .add_space
                                .as_ref()
                                .is_some_and(|f| f.new_folder.is_some())
                            {
                                shell.add_space_descend(path.to_owned(), false, cx);
                            }
                        } else if let Some(draft) = shell
                            .add_space
                            .as_mut()
                            .and_then(|f| f.new_folder.as_mut())
                        {
                            draft.busy = false;
                            draft.error = Some("The folder could not be created.".into());
                        }
                    }
                    Err(err) => {
                        if let Some(draft) = shell
                            .add_space
                            .as_mut()
                            .and_then(|f| f.new_folder.as_mut())
                        {
                            draft.busy = false;
                            draft.error = Some(err.to_string().into());
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// ListFolders on the flow's device (relay-forwarded when remote).
    pub(super) fn load_space_folders(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let engine = self.project_owner().read(cx).engine().cloned();
        let local = self.project_owner().read(cx).local_device_id.clone();
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.focus_pending = true;
        let device_id = flow.device.as_ref().map(|d| d.id.clone());
        let went_home = path.is_none();
        flow.browser_path = path.clone();
        flow.browser = Loadable::Loading;
        flow.active = 0;
        flow.list_scroll.set_offset(gpui::Point::default());
        let Some(engine) = engine else {
            flow.browser = Loadable::Error("Device is not connected".into());
            cx.notify();
            return;
        };
        flow.load_task = Some(cx.spawn(async move |this, cx| {
            let mut params = serde_json::Map::new();
            if let Some(p) = &path {
                params.insert("path".into(), serde_json::Value::String(p.clone()));
            }
            // Only target remote devices — local calls skip the relay.
            if let (Some(target), local) = (&device_id, &local)
                && local.as_deref() != Some(target.as_str())
            {
                params.insert(
                    "targetDeviceId".into(),
                    serde_json::Value::String(target.clone()),
                );
            }
            let result = engine
                .client()
                .call(methods::LIST_FOLDERS, serde_json::Value::Object(params))
                .await;
            this.update(cx, |shell, cx| {
                if let Some(flow) = shell.add_space.as_mut() {
                    flow.browser = match result {
                        Ok(value) => match serde_json::from_value::<FolderListing>(value) {
                            Ok(listing) => {
                                // A pathless browse resolved home — remember it
                                // so the breadcrumbs can fold it into the
                                // device crumb.
                                if went_home {
                                    flow.home = Some(listing.path.clone());
                                }
                                Loadable::Ready(listing)
                            }
                            Err(err) => Loadable::Error(err.to_string()),
                        },
                        Err(err) => Loadable::Error(err.to_string()),
                    };
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Submit a native folder selection through the same deduplication and
    /// mutation path as the remote browser.
    pub(super) fn open_native_project_folder(
        &mut self,
        device: Device,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.device = Some(device);
        flow.step = ProjectStep::Folders;
        flow.browser_path = Some(path.clone());
        flow.browser = Loadable::Ready(FolderListing {
            path,
            entries: Vec::new(),
            truncated: false,
        });
        self.submit_add_space(cx);
    }

    /// Create the space for the browser's current folder.
    fn submit_add_space(&mut self, cx: &mut Context<Self>) {
        let owner = self.project_owner().clone();
        let Some(engine) = owner.read(cx).engine().cloned() else {
            return;
        };
        let Some(flow) = self.add_space.as_ref() else {
            return;
        };
        if flow.submit_busy || flow.step != ProjectStep::Folders {
            return;
        }
        let Some(device) = flow.device.clone() else {
            return;
        };
        let Some(listing) = flow.browser.ready() else {
            return;
        };
        let path = listing.path.clone();
        if let Some(setup) = &self.project_parent_setup {
            setup
                .parent
                .update(cx, |input, cx| input.set_text(path, cx));
            self.close_add_space(cx);
            return;
        }
        let git_detected = flow.browser_repo;
        // Same (device, folder) already has a space → just switch to it. The
        // engine dedupes this case too (a createSpace for a duplicate pair
        // no-ops), so creating would leave the minted id dangling.
        if let Some(existing) = owner
            .read(cx)
            .spaces
            .iter()
            .find(|s| s.device_id == device.id && same_folder_path(&s.path, &path))
            .map(|s| s.id.clone())
        {
            self.close_add_space(cx);
            self.land_in_owned_space(&owner, existing, cx);
            return;
        }
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.submit_busy = true;
        flow.error = None;
        let space_id = uuid::Uuid::new_v4().to_string();
        // Optimistic echo: the watch frame carrying the real row replaces it
        // by id (apply_spaces re-sorts; same-id upsert is idempotent).
        let space = Space {
            id: space_id.clone(),
            device_id: device.id.clone(),
            path: path.clone(),
            name: None,
            git_detected,
            git_checked_at: None,
            checkout_id: None,
            repository_id: None,
            remote_repository: None,
            created_at: Utc::now(),
        };
        owner.update(cx, |s, cx| {
            if !s.spaces.iter().any(|existing| existing.id == space.id) {
                s.spaces.push(space);
            }
            cx.notify();
        });
        let params = serde_json::json!({
            "op": "createSpace",
            "spaceId": space_id,
            "deviceId": device.id,
            "path": path,
            "gitDetected": git_detected,
        });
        let submit_id = space_id.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |shell, cx| {
                match result {
                    Ok(_) => {
                        shell.close_add_space(cx);
                        shell.land_in_owned_space(&owner, submit_id.clone(), cx);
                    }
                    Err(err) => {
                        // Roll the optimistic row back; surface the error inline.
                        owner.update(cx, |s, cx| {
                            s.spaces.retain(|space| space.id != submit_id);
                            cx.notify();
                        });
                        if let Some(flow) = shell.add_space.as_mut() {
                            flow.submit_busy = false;
                            flow.error = Some(format!("{err}").into());
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(flow) = self.add_space.as_mut() {
            flow.submit_task = Some(task);
        }
        cx.notify();
    }

    /// Back traverses folders, then locations, then devices.
    fn add_space_go_up(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = &self.add_space else {
            return;
        };
        match flow.step {
            ProjectStep::Devices => return,
            ProjectStep::Locations => self.add_space_back_to(ProjectStep::Devices, cx),
            ProjectStep::Folders => {
                let listing = flow.browser.ready();
                let root = flow
                    .location
                    .as_ref()
                    .and_then(|(_, path)| path.as_deref())
                    .or(flow.home.as_deref());
                let parent = listing
                    .filter(|l| !root.is_some_and(|root| same_folder_path(&l.path, root)))
                    .and_then(|l| parent_path(&l.path));
                if let Some(parent) = parent {
                    self.add_space_descend(parent, false, cx);
                } else {
                    self.add_space_back_to(ProjectStep::Locations, cx);
                }
            }
        }
    }

    /// Palette keys (bubbling from the focused search input) — every legend
    /// maps to a REAL key: ↑↓ (or ctrl-n/p) navigate, →/⏎ open the
    /// highlighted folder, ← up a level, ⇥ completes the query to the
    /// previewed folder name, ⌘⏎ add the OPEN folder, ⌫ (empty query) also
    /// goes up, esc closes. (Typing `/` also descends — see the Edited
    /// subscription.)
    fn add_space_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        if self
            .add_space
            .as_ref()
            .is_some_and(|flow| flow.new_folder.is_some())
        {
            match event.keystroke.key.as_str() {
                "escape" => {
                    self.cancel_add_space_new_folder(cx);
                    cx.stop_propagation();
                }
                "enter" => {
                    self.submit_add_space_new_folder(cx);
                    cx.stop_propagation();
                }
                _ => {}
            }
            return;
        }
        // ←/→ act on the FOLDERS, not the text cursor — the palette is a
        // navigator first; queries are short and edited with ⌫.
        match event.keystroke.key.as_str() {
            "right" => {
                self.add_space_open_active(cx);
                return;
            }
            "left" => {
                self.add_space_go_up(cx);
                return;
            }
            // Unbound in "PaletteSearch" (like enter), so it bubbles here
            // instead of editing text or moving focus.
            "tab" => {
                self.add_space_accept_completion(cx);
                return;
            }
            _ => {}
        }
        let key = popover::classify_key(
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        );
        match key {
            popover::MenuKey::Escape => {
                self.close_add_space(cx);
                cx.stop_propagation();
            }
            popover::MenuKey::Up | popover::MenuKey::Down => {
                let count = match self.add_space.as_ref().map(|f| f.step) {
                    Some(ProjectStep::Devices) => self.add_space_devices(cx).len(),
                    Some(ProjectStep::Locations) => self.add_space_locations(cx).len(),
                    _ => self.add_space_folder_rows(cx).len(),
                };
                let delta = if key == popover::MenuKey::Up { -1 } else { 1 };
                if let Some(flow) = self.add_space.as_mut() {
                    flow.active = popover::menu_step(Some(flow.active), count, delta).unwrap_or(0);
                    // Keep the highlighted row in view as the cursor walks
                    // past the viewport (user-reported: the list didn't
                    // follow the keyboard).
                    flow.list_scroll.scroll_to_item(flow.active);
                    cx.notify();
                }
            }
            // ⏎ opens the highlighted folder (an alias for →); the space is
            // added with ⌘⏎ — and the chord acts on the folder OPEN in the
            // breadcrumbs, not the highlight. The highlight auto-rests on the
            // first row, so a chord that took it would add arbitrary
            // subfolders; the usual target (a repo root full of subfolders)
            // is only ever "the folder you're standing in".
            popover::MenuKey::Enter => self.add_space_open_active(cx),
            popover::MenuKey::ModEnter => self.submit_add_space(cx),
            popover::MenuKey::Backspace => {
                let empty = self
                    .add_space
                    .as_ref()
                    .is_some_and(|f| f.search.read(cx).is_empty());
                if empty {
                    self.add_space_go_up(cx);
                }
            }
            popover::MenuKey::Other => {}
        }
    }

    pub(super) fn close_project_crumb_menu(&mut self, cx: &mut Context<Self>) {
        if self.project_crumb_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.project_crumb_menu);
            cx.notify();
        }
    }

    /// The folders folded into the `…` crumb, in path order.
    fn render_project_crumb_menu(
        &self,
        hidden: &[(String, String)],
        closing: Option<std::time::Instant>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = hidden.iter().enumerate().map(|(ix, (name, full))| {
            let full = full.clone();
            popover::menu_row(theme, false, format!("project-crumb-menu-{ix}"))
                .id(("project-crumb-menu", ix))
                .child(
                    icon(icons::FOLDER)
                        .size(px(16.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .child(div().min_w_0().truncate().child(name.clone()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.project_crumb_menu = popover::Popup::default();
                    this.add_space_descend(full.clone(), false, cx);
                }))
        });
        let card = popover::popover_card(theme)
            .id("project-crumb-menu")
            .min_w(px(180.0))
            .max_w(px(280.0))
            .max_h(px(280.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_project_crumb_menu(cx)))
            .children(rows);
        popover::anchored_menu_below_layer(
            "project-crumb-menu",
            card.into_any_element(),
            closing,
            6.0,
            3,
        )
    }

    /// The same glass, header, row rhythm, scroll gutters and footer as Cmd+K.
    pub(super) fn render_add_space_overlay(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.project_setup.is_some() {
            return self.render_project_setup(viewport, window, cx);
        }
        let theme = Theme::of(cx).for_popup();
        let flow = self.add_space.as_mut()?;
        if let Some(draft) = flow.new_folder.as_mut()
            && std::mem::take(&mut draft.focus_pending)
        {
            window.focus(&draft.input.focus_handle(cx), cx);
        } else if std::mem::take(&mut flow.focus_pending) {
            window.focus(&flow.search.focus_handle(cx), cx);
        }
        let step = flow.step;
        let search = flow.search.clone();
        let focus = flow.focus.clone();
        let scroll = flow.list_scroll.clone();
        let device = flow.device.clone();
        let listing = flow.browser.ready().cloned();
        let location = flow.location.clone();
        let home = flow.home.clone();
        let browser_path = flow.browser_path.clone();
        let load_error = flow.browser.error().map(str::to_string);
        let error = flow.error.clone();
        let busy = flow.submit_busy;
        let new_folder = flow.new_folder.as_ref().map(|draft| {
            (
                draft.input.clone(),
                draft.busy,
                draft.error.clone(),
                !draft.input.read(cx).text().trim().is_empty(),
            )
        });
        let active = flow.active;
        let loading = matches!(flow.browser, Loadable::Idle | Loadable::Loading);
        let drives_loading = matches!(flow.drives, Loadable::Loading);
        let home_loading = flow.home_search.loading;
        let home_status = if flow.home_search.indexing {
            Some("Indexing…")
        } else if home_loading {
            Some("Searching…")
        } else {
            None
        };
        let ghost = self
            .add_space_completion(cx)
            .map(|(_, suffix)| SharedString::from(suffix));
        search.update(cx, |input, cx| {
            input.set_ghost(ghost, cx);
        });
        let query = search.read(cx).text().to_string();
        // Cmd+K's row rhythm: 30px rows, 16px muted glyphs, 8px list gutters.
        let row = |ix: usize| {
            popover::menu_row(&theme, ix == active, format!("project-result-{ix}"))
                .id(("project-result", ix))
                .rounded(px(popover::PALETTE_ITEM_RADIUS))
                .min_h(px(30.0))
                .py(px(4.0))
                // Pointer motion moves the highlight, so hover and keyboard
                // never light two rows. Motion only: rows scrolling under a
                // resting pointer must not steal the keyboard's place.
                .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                    if let Some(flow) = this.add_space.as_mut()
                        && flow.active != ix
                    {
                        flow.active = ix;
                        cx.notify();
                    }
                }))
        };
        let glyph_el = |glyph: &'static str| {
            icon(glyph)
                .size(px(16.0))
                .flex_none()
                .text_color(theme.text_muted)
        };
        let label_el = |label: String| {
            div().flex_1().min_w_0().child(popover::search_highlight(
                label.into(),
                Some(&query),
                &theme,
            ))
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        match step {
            ProjectStep::Devices => {
                for (ix, device) in self.add_space_devices(cx).into_iter().enumerate() {
                    // Another computer's own device is listed while connected.
                    let online = self.project_owner_for(&device.id, cx) != self.state
                        || self.state.read(cx).device_online(&device.id, Utc::now());
                    let name = device.name.clone();
                    rows.push(
                        row(ix)
                            .child(glyph_el(device_glyph(&device.platform)))
                            .child(label_el(name))
                            .child(
                                div()
                                    .size(px(5.0))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(if online {
                                        theme.success
                                    } else {
                                        theme.text_faint
                                    }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.add_space_pick_device(device.clone(), cx)
                            }))
                            .into_any_element(),
                    );
                }
            }
            ProjectStep::Locations => {
                for (ix, (name, path)) in self.add_space_locations(cx).into_iter().enumerate() {
                    let glyph = if path.is_none() {
                        icons::HOME
                    } else {
                        icons::HARD_DRIVE
                    };
                    let label = name.clone();
                    rows.push(
                        row(ix)
                            .child(glyph_el(glyph))
                            .child(label_el(label))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.add_space_goto_location(name.clone(), path.clone(), cx)
                            }))
                            .into_any_element(),
                    );
                }
            }
            ProjectStep::Folders => {
                if !loading && load_error.is_none() {
                    let base = listing.as_ref().map(|l| l.path.as_str()).unwrap_or("");
                    let mut first_home = true;
                    for (ix, folder) in self.add_space_folder_rows(cx).into_iter().enumerate() {
                        let entry = match folder {
                            FolderRow::Local(entry) => entry,
                            FolderRow::Home(found) => {
                                let el = home_folder_row(row(ix), &found, &query, &theme, cx);
                                rows.push(if std::mem::take(&mut first_home) {
                                    div()
                                        .flex()
                                        .flex_col()
                                        .when(ix > 0, |el| el.pt(px(6.0)))
                                        .child(home_folders_header(&theme, home_status))
                                        .child(el)
                                        .into_any_element()
                                } else {
                                    el.into_any_element()
                                });
                                continue;
                            }
                        };
                        let full = crate::pickers::child_path(base, &entry.name);
                        let is_repo = entry.is_repo;
                        rows.push(
                            row(ix)
                                .child(glyph_el(icons::FOLDER))
                                .child(label_el(entry.name))
                                .when(is_repo, |el| {
                                    el.child(
                                        icon(icons::GIT_BRANCH)
                                            .size(px(14.0))
                                            .flex_none()
                                            .text_color(theme.text_muted),
                                    )
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.add_space_descend(full.clone(), is_repo, cx)
                                }))
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        if let Some(flow) = self.add_space.as_mut() {
            flow.active = flow.active.min(rows.len().saturating_sub(1));
        }
        let count = rows.len();
        // End spacing belongs to the content, so it scrolls out of the fade
        // instead of leaving a permanent gutter beside the chrome (Cmd+K).
        let rows = rows.into_iter().enumerate().map(|(ix, content)| {
            div()
                .flex_none()
                .px(px(8.0))
                .when(ix == 0, |row| row.pt(px(8.0)))
                .when(ix + 1 == count, |row| row.pb(px(8.0)))
                .child(content)
        });
        let mut results = div()
            .id("project-results")
            .min_h_0()
            .max_h(px(command_palette::palette_results_height(viewport)))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .flex()
            .flex_col()
            .gap(px(SIDEBAR_LIST_GAP))
            .children(rows);
        if step == ProjectStep::Folders && loading {
            results = results.child(div().p(px(8.0)).child(popover::skeleton_rows(
                "project-loading",
                &theme,
                5,
                cx.entity_id(),
                cx,
            )));
        } else if let Some(message) = load_error.filter(|_| step == ProjectStep::Folders) {
            results = results.child(
                popover::error_row(&theme, &message).p(px(16.0)).child(
                    popover::btn_ghost(&theme, &tr(cx, msg::chat::attempts_retry), "project-retry")
                        .id("project-retry")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let path = this.add_space.as_ref().and_then(|f| f.browser_path.clone());
                            this.load_space_folders(path, cx);
                        })),
                ),
            );
        } else if count == 0 && !(step == ProjectStep::Locations && drives_loading) {
            let (title, hint) = match step {
                ProjectStep::Devices => ("No devices found", "Try another device name.".into()),
                ProjectStep::Locations => {
                    ("No locations found", "Try Home or a drive name.".into())
                }
                ProjectStep::Folders if query.is_empty() => (
                    "No folders here",
                    format!(
                        "Add this folder with {}, or go back with ←.",
                        crate::settings::badge_combo("mod-enter")
                    ),
                ),
                ProjectStep::Folders if home_loading => (
                    "Searching Home…",
                    "Looking for matching folders anywhere under Home.".to_string(),
                ),
                ProjectStep::Folders if home_status == Some("Indexing…") => (
                    "No folders match yet",
                    "Home is still being indexed — keep typing or try again.".to_string(),
                ),
                ProjectStep::Folders => (
                    "No folders match",
                    "Type a path like ~/code or /mnt to jump there.".to_string(),
                ),
            };
            results = results.child(command_palette::palette_empty(&theme, title, hint));
        }
        if step == ProjectStep::Locations && drives_loading {
            results = results.child(
                div()
                    .px(px(16.0))
                    .pb(px(8.0))
                    .text_color(theme.text_muted)
                    .text_size(crate::typography::text_xs())
                    .child(tr(cx, msg::native::loading_locations)),
            );
        }
        let results = command_palette::palette_results_fade(results, &scroll);

        // Breadcrumbs: one line that scrolls sideways under edge fades rather
        // than wrapping, and follows the open folder as the path grows. Deep
        // paths fold their middle folders into a `…` menu.
        let mut specs: Vec<Crumb> = vec![Crumb {
            name: "New project".into(),
            glyph: None,
            current: step == ProjectStep::Devices,
            target: CrumbTarget::Devices,
        }];
        let mut crumb_key = String::new();
        if let Some(device) = device {
            crumb_key.push_str(&device.id);
            specs.push(Crumb {
                name: device.name.into(),
                glyph: Some(device_glyph(&device.platform)),
                current: step == ProjectStep::Locations,
                target: CrumbTarget::Locations,
            });
        }
        let mut hidden: Vec<(String, String)> = Vec::new();
        if let Some((name, path)) = location {
            let root = path.clone().or(home.clone());
            // While a descend loads, keep showing the REQUESTED path so the
            // trail doesn't collapse to the location and pop back.
            let open_path = listing
                .as_ref()
                .map(|l| l.path.clone())
                .or(browser_path)
                .or(root.clone());
            let at_root = open_path.is_none()
                || open_path
                    .as_deref()
                    .zip(root.as_deref())
                    .is_some_and(|(open, root)| same_folder_path(open, root));
            crumb_key.push_str(&name);
            specs.push(Crumb {
                name: name.clone().into(),
                glyph: Some(if path.is_none() {
                    icons::HOME
                } else {
                    icons::HARD_DRIVE
                }),
                current: at_root,
                target: CrumbTarget::Location(name, path),
            });
            if let Some(open_path) = open_path {
                crumb_key.push_str(&open_path);
                let mut folders: Vec<(String, String)> = breadcrumbs(&open_path)
                    .into_iter()
                    .filter(|(_, full)| !root.as_deref().is_some_and(|root| path_under(root, full)))
                    .collect();
                hidden = fold_crumb_folders(&mut folders);
                if !hidden.is_empty() {
                    specs.push(Crumb {
                        name: "…".into(),
                        glyph: None,
                        current: false,
                        target: CrumbTarget::More,
                    });
                }
                for (name, full) in folders {
                    specs.push(Crumb {
                        name: name.into(),
                        glyph: None,
                        current: same_folder_path(&full, &open_path),
                        target: CrumbTarget::Folder(full),
                    });
                }
            }
        }
        if hidden.is_empty() && self.project_crumb_menu.get().is_some() {
            self.project_crumb_menu = popover::Popup::default();
        }
        let menu_open = self.project_crumb_menu.is_open();
        let menu_closing = self.project_crumb_menu.closing_since();
        let menu_mounted = self.project_crumb_menu.get().is_some();
        let mut trail: Vec<AnyElement> = Vec::new();
        for (ix, spec) in specs.into_iter().enumerate() {
            if ix > 0 {
                trail.push(
                    icon(icons::ALT_ARROW_RIGHT)
                        .size(px(12.0))
                        .flex_none()
                        .text_color(theme.text_faint)
                        .into_any_element(),
                );
            }
            let group: SharedString = format!("project-crumb-{ix}").into();
            let more = matches!(spec.target, CrumbTarget::More);
            let color = if spec.current || (more && menu_open) {
                theme.text
            } else {
                theme.text_muted
            };
            let long = spec.name.chars().count() > 26;
            let mut el = div()
                .id(group.clone())
                .group(group.clone())
                .relative()
                .flex_none()
                .h(px(24.0))
                .px(px(6.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_color(color)
                .when(more, |el| el.min_w(px(24.0)).justify_center())
                .when(more && menu_open, |el| el.bg(theme.element_hover))
                .when_some(spec.glyph, |el, glyph| {
                    el.child(
                        icon(glyph)
                            .size(px(14.0))
                            .flex_none()
                            .text_color(color)
                            .group_hover(group.clone(), |s| s.text_color(theme.text)),
                    )
                })
                .child(div().max_w(px(180.0)).truncate().child(spec.name.clone()))
                .when(long, |el| el.tip(spec.name.clone()));
            // The open crumb is where you already are: no hover, no click.
            if !spec.current {
                el = el
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(if more {
                        SharedString::from("Show hidden folders")
                    } else {
                        spec.name.clone()
                    })
                    .hover(|s| s.bg(theme.element_hover).text_color(theme.text));
                el = match spec.target {
                    CrumbTarget::Devices => el.on_click(cx.listener(|this, _, _, cx| {
                        this.add_space_back_to(ProjectStep::Devices, cx)
                    })),
                    CrumbTarget::Locations => el.on_click(cx.listener(|this, _, _, cx| {
                        this.add_space_back_to(ProjectStep::Locations, cx)
                    })),
                    CrumbTarget::Location(name, path) => {
                        el.on_click(cx.listener(move |this, _, _, cx| {
                            this.add_space_goto_location(name.clone(), path.clone(), cx)
                        }))
                    }
                    CrumbTarget::Folder(full) => el.on_click(cx.listener(move |this, _, _, cx| {
                        this.add_space_descend(full.clone(), false, cx)
                    })),
                    CrumbTarget::More => el
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, _| {
                                this.project_crumb_menu.note_trigger_press()
                            }),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            // A press that found the menu open closes it.
                            if this.project_crumb_menu.take_press_was_open() {
                                this.close_project_crumb_menu(cx);
                            } else {
                                this.project_crumb_menu.open(());
                            }
                            cx.notify();
                        })),
                };
            }
            if more && menu_mounted {
                el = el.child(self.render_project_crumb_menu(&hidden, menu_closing, &theme, cx));
            }
            trail.push(el.into_any_element());
        }
        let crumb_scroll = self.add_space.as_mut().map(|flow| {
            // Reveal the open folder whenever the path changes; otherwise
            // leave the strip where the user scrolled it.
            if flow.crumb_key != crumb_key {
                flow.crumb_key = crumb_key;
                flow.crumb_scroll
                    .scroll_to_item(trail.len().saturating_sub(1));
            }
            flow.crumb_scroll.clone()
        })?;
        let trail = div()
            .id("project-crumbs")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(2.0))
            .overflow_x_scroll()
            .track_scroll(&crumb_scroll)
            .children(trail);
        // ← mirrors the Left key: up one level, and back to Cmd+K from the
        // first step.
        let back_label = if step == ProjectStep::Devices {
            "Back to commands"
        } else {
            "Back"
        };
        let crumbs = div()
            .h(px(36.0))
            .flex_none()
            .px(px(12.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .border_b_1()
            .border_color(crate::theme::hairline(0.06))
            .text_size(crate::typography::text_xs())
            .child(
                div()
                    .id("project-crumb-back")
                    .group("project-crumb-back")
                    .size(px(24.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(back_label)
                    .tip(back_label)
                    .hover(|s| s.bg(theme.element_hover))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.add_space.as_ref().map(|f| f.step) == Some(ProjectStep::Devices) {
                            this.close_add_space(cx);
                            this.toggle_command_palette(window, cx);
                        } else {
                            this.add_space_go_up(cx);
                        }
                    }))
                    .child(
                        icon(icons::ARROW_LEFT)
                            .size(px(16.0))
                            .text_color(theme.text_muted)
                            .group_hover("project-crumb-back", |s| s.text_color(theme.text)),
                    ),
            )
            .child(
                crate::edge_fade::edge_faded(18.0, false, false, trail)
                    .fade_left(true)
                    .fade_right(true)
                    .fade_overflow_x(&crumb_scroll),
            )
            .when(
                step == ProjectStep::Folders && listing.is_some() && new_folder.is_none(),
                |el| {
                    el.child(
                        div()
                            .id("project-new-folder")
                            .group("project-new-folder")
                            .size(px(24.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .role(gpui::Role::Button)
                            .aria_label("New folder")
                            .tip("New folder")
                            .hover(|s| s.bg(theme.element_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_add_space_new_folder(cx);
                            }))
                            .child(
                                icon(icons::FOLDER_ADD)
                                    .size(px(15.0))
                                    .text_color(theme.text_muted)
                                    .group_hover("project-new-folder", |s| {
                                        s.text_color(theme.text)
                                    }),
                            ),
                    )
                },
            );

        let new_folder_bar = new_folder.map(|(input, creating, nf_error, has_name)| {
            let can_create = !creating && has_name;
            div()
                .flex_none()
                .px(px(12.0))
                .py(px(6.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .border_b_1()
                .border_color(crate::theme::hairline(0.06))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            icon(icons::FOLDER_ADD)
                                .size(px(15.0))
                                .flex_none()
                                .text_color(theme.text_muted),
                        )
                        .child(div().flex_1().min_w_0().child(input))
                        .child(
                            div()
                                .id("project-new-folder-create")
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(6.0))
                                .text_size(crate::typography::text_xs())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(if can_create {
                                    theme.text_strong
                                } else {
                                    theme.text_muted
                                })
                                .role(gpui::Role::Button)
                                .when(can_create, |el| {
                                    el.cursor_pointer()
                                        .hover(|s| s.bg(theme.element_hover))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_add_space_new_folder(cx);
                                        }))
                                })
                                .when(!can_create, |el| el.opacity(0.5))
                                .child(if creating { "Creating…" } else { "Create" }),
                        )
                        .child(
                            div()
                                .id("project-new-folder-cancel")
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(6.0))
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_muted)
                                .cursor_pointer()
                                .role(gpui::Role::Button)
                                .hover(|s| s.bg(theme.element_hover).text_color(theme.text))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_add_space_new_folder(cx);
                                }))
                                .child("Cancel"),
                        ),
                )
                .when_some(nf_error, |el, nf_error| {
                    el.child(
                        div()
                            .pl(px(23.0))
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.danger)
                            .child(nf_error),
                    )
                })
        });

        let shortcut = {
            let id = ShortcutId::NewProject;
            let combo = self.settings.keymap.get(id);
            let valid = Keystroke::parse(&platform_combo(combo)).is_ok();
            crate::settings::badge_combo(if valid { combo } else { id.default_combo() })
        };
        let can_add = !busy && listing.is_some();
        let add_label = if self.project_parent_setup.is_some() {
            "Choose folder"
        } else {
            "Add project"
        };
        let footer = command_palette::palette_footer()
            .child(command_palette::command_key_hint(&theme, "↑ ↓", "Navigate"))
            .child(command_palette::command_key_hint(
                &theme,
                "↵",
                if step == ProjectStep::Folders {
                    "Open"
                } else {
                    "Select"
                },
            ))
            .when(step != ProjectStep::Devices, |el| {
                el.child(command_palette::command_key_hint(&theme, "←", "Back"))
            })
            .child(command_palette::command_key_hint(&theme, "Esc", "Close"))
            .when(step == ProjectStep::Folders, |el| {
                el.child(div().flex_1()).child(
                    div()
                        .id("project-add")
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        // Even 3px around the key chip, concentric corners
                        // (chip 5px + 3px); negative margins keep the footer
                        // height and the label on the footer's right inset.
                        .pl(px(3.0))
                        .pr(px(8.0))
                        .py(px(3.0))
                        .my(px(-3.0))
                        .mr(px(-8.0))
                        .rounded(px(8.0))
                        .role(gpui::Role::Button)
                        .aria_label(add_label)
                        .when(can_add, |el| {
                            el.cursor_pointer()
                                .hover(|s| s.bg(crate::theme::card_selected_bg()))
                                .active(|s| s.opacity(0.8))
                                .on_click(cx.listener(|this, _, _, cx| this.submit_add_space(cx)))
                        })
                        .when(!can_add, |el| el.opacity(0.5))
                        .child(popover::kbd_hint(
                            &theme,
                            &crate::settings::badge_combo("mod-enter"),
                        ))
                        .child(
                            div()
                                .text_size(crate::typography::text_xs())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text_strong)
                                .child(if busy { "Adding…" } else { add_label }),
                        ),
                )
            });
        let card =
            command_palette::palette_card("add-space-palette", &focus, viewport, &theme)
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    this.add_space_key(event, cx)
                }))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    // The crumb menu floats outside the card; its own
                    // mouse-down-out dismisses it without closing the palette.
                    if this.project_crumb_menu.get().is_some() {
                        return;
                    }
                    this.close_add_space(cx);
                }))
                .child(command_palette::palette_header(
                    &theme,
                    search.into_any_element(),
                    popover::kbd_hint(&theme, &shortcut),
                ))
                .child(
                    command_palette::palette_panel(&theme)
                        .child(crumbs)
                        .children(new_folder_bar)
                        .child(results)
                        .when_some(error, |el, error| {
                            el.child(
                                div()
                                    .px(px(16.0))
                                    .pb(px(8.0))
                                    .text_size(crate::typography::text_xs())
                                    .text_color(theme.danger)
                                    .child(error),
                            )
                        }),
                )
                .child(footer);
        Some(command_palette::palette_overlay(viewport, card))
    }

    // ---- space context menu / rename / delete overlays ----

    pub(super) fn close_space_menu(&mut self, cx: &mut Context<Self>) {
        if self.space_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.space_menu);
            cx.notify();
        }
    }

    pub(super) fn open_rename_space(
        &mut self,
        on: &RowComputer,
        space_id: String,
        cx: &mut Context<Self>,
    ) {
        self.close_space_menu(cx);
        let current = on
            .source
            .read(cx)
            .space_row(&space_id)
            .map(|s| s.display_name().to_string())
            .unwrap_or_default();
        let input = cx.new(|cx| ComposerInput::new("Project name", cx));
        input.update(cx, |input, cx| input.set_text(current, cx));
        let events = cx.subscribe(&input, |this: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.submit_rename_space(cx);
            }
        });
        self.rename_space_dialog = Some(RenameSpaceDialog {
            computer: on.key.clone(),
            space_id,
            input,
            focus_pending: true,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn submit_rename_space(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.rename_space_dialog.take() else {
            return;
        };
        let name = dialog.input.read(cx).text().trim().to_string();
        if !name.is_empty()
            && let Some(on) = &self.row_computer(&dialog.computer, cx)
        {
            self.mutate(on, serde_json::json!({ "op": "renameSpace", "spaceId": dialog.space_id, "name": name }),
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn delete_space(
        &mut self,
        on: &RowComputer,
        space_id: String,
        cx: &mut Context<Self>,
    ) {
        self.delete_space_confirm = None;
        self.mutate(
            on,
            serde_json::json!({ "op": "deleteSpace", "spaceId": space_id }),
            cx,
        );
        cx.notify();
    }

    /// Space context menu + rename dialog + delete confirm (appended to the
    /// shell's overlay list).
    pub(super) fn render_space_overlays(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let mut overlays: Vec<AnyElement> = Vec::new();

        if let Some((computer, space_id, position)) = self.space_menu.get().cloned() {
            let closing = self.space_menu.closing_since();
            let rename_computer = computer.clone();
            let delete_computer = computer.clone();
            let rename_id = space_id.clone();
            let delete_id = space_id.clone();
            let archive_id = space_id.clone();
            let usage_id = space_id.clone();
            // Compact rows, as the Pull requests page's menu uses.
            let compact = |row: gpui::Div| {
                row.py(px(5.0))
                    .gap(px(8.0))
                    .text_size(crate::typography::text_xs())
            };
            let automation_id = space_id.clone();
            let archive_computer = computer.clone();
            // Usage and Automations are recorded and run by this computer;
            // another computer's project offers neither.
            let local = computer == crate::computers::LOCAL;
            let menu = popover::popover_card(&theme)
                .w(px(184.0))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.close_space_menu(cx);
                }))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    compact(popover::menu_row(
                        &theme,
                        self.space_menu_active == 0,
                        format!("space-menu-rename-{space_id}"),
                    ))
                    .id("space-menu-rename")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = rename_id.clone();
                        this.on_row_computer(&rename_computer, cx, |this, on, cx| {
                            this.open_rename_space(on, id, cx)
                        });
                    }))
                    .child(icon(icons::PEN).size(px(14.0)).text_color(theme.text_muted))
                    .child(SharedString::from("Rename…")),
                )
                .child(
                    compact(popover::menu_row(
                        &theme,
                        self.space_menu_active == 1,
                        format!("space-menu-archives-{space_id}"),
                    ))
                    .id("space-menu-archives")
                    .role(gpui::Role::MenuItem)
                    .aria_label(tr(cx, msg::chat::archived_chats_page_archived_chats))
                    .tab_index(0)
                    .child(
                        icon("icons/project-archive.svg")
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
                    .child(tr(cx, msg::chat::archived_chats_page_archived_chats))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(on) = this.row_computer(&archive_computer, cx) {
                            this.open_project_archives(&on, archive_id.clone(), window, cx)
                        }
                    })),
                )
                .child(
                    compact(popover::menu_row(
                        &theme,
                        self.space_menu_active == 2,
                        format!("space-menu-usage-{space_id}"),
                    ))
                    .id("space-menu-usage")
                    .role(gpui::Role::MenuItem)
                    .aria_label(tr(cx, msg::usage::usage_dashboard_usage))
                    .tab_index(0)
                    .child(
                        icon("icons/analytics.svg")
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
                    .child(tr(cx, msg::usage::usage_dashboard_usage))
                    .when(!local, |row| {
                        row.opacity(0.5)
                            .tip("Usage is kept for this computer's projects")
                    })
                    .when(local, |row| {
                        row.on_click(cx.listener(move |this, _, _, cx| {
                            this.open_usage(Some(usage_id.clone()), true, cx)
                        }))
                    }),
                )
                .child(
                    compact(popover::menu_row(
                        &theme,
                        self.space_menu_active == 3,
                        format!("space-menu-automations-{space_id}"),
                    ))
                    .id("space-menu-automations")
                    .role(gpui::Role::MenuItem)
                    .aria_label("Automations")
                    .tab_index(0)
                    .child(
                        icon(icons::ACTION_PLAY)
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
                    .child("Automations")
                    .when(!local, |row| {
                        row.opacity(0.5)
                            .tip("Automations run on this computer's projects")
                    })
                    .when(local, |row| {
                        row.on_click(cx.listener(move |this, _, _, cx| {
                            this.open_automations(automation_id.clone(), cx)
                        }))
                    }),
                )
                .child(
                    div()
                        .mx(px(-4.0))
                        .my(px(4.0))
                        .h(px(1.0))
                        .bg(theme.border.opacity(0.6)),
                )
                .child(
                    compact(popover::menu_row(
                        &theme,
                        self.space_menu_active == 4,
                        format!("space-menu-delete-{space_id}"),
                    ))
                    .id("space-menu-delete")
                    .text_color(theme.danger)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_space_menu(cx);
                        this.delete_space_confirm =
                            Some((delete_computer.clone(), delete_id.clone()));
                        cx.notify();
                    }))
                    .child(
                        icon(icons::TRASH_BIN_MINIMALISTIC)
                            .size(px(14.0))
                            .text_color(theme.danger),
                    )
                    .child(SharedString::from("Remove…")),
                )
                .into_any_element();
            overlays.push(popover::menu_at(
                "space-context-menu",
                position,
                menu,
                closing,
            ));
        }

        if let Some(dialog) = &mut self.rename_space_dialog {
            if std::mem::take(&mut dialog.focus_pending) {
                window.focus(&dialog.input.focus_handle(cx), cx);
            }
            let input = dialog.input.clone();
            // The Pull requests page's Merge button sets the action style.
            let small_button = |id: &'static str, tone| {
                crate::settings::widgets::action_button(&theme, tone)
                    .id(id)
                    .debug_selector(move || id.into())
                    .role(gpui::Role::Button)
                    .flex_none()
                    .min_h(px(26.0))
                    .px(px(10.0))
                    .py_0()
            };
            let card = popover::dialog_card(&theme)
                .w(px(300.0))
                .p(px(14.0))
                .rounded(px(12.0))
                .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" {
                        this.rename_space_dialog = None;
                        cx.notify();
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .text_size(crate::typography::text_sm())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_strong)
                        .child("Rename project"),
                )
                .child(
                    div()
                        .mt(px(10.0))
                        .child(popover::dialog_field(input.into_any_element())),
                )
                .child(
                    div()
                        .mt(px(12.0))
                        .flex()
                        .justify_end()
                        .gap(px(6.0))
                        .child(
                            small_button(
                                "rename-space-cancel",
                                crate::settings::widgets::ActionTone::Quiet,
                            )
                            .aria_label(tr(cx, msg::common::cancel))
                            .child(tr(cx, msg::common::cancel))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rename_space_dialog = None;
                                cx.notify();
                            })),
                        )
                        .child(
                            small_button(
                                "rename-space-save",
                                crate::settings::widgets::ActionTone::Solid,
                            )
                            .aria_label("Rename")
                            .text_color(gpui::white())
                            .child(
                                crate::icons::icon(icons::PEN)
                                    .size(px(13.0))
                                    .text_color(gpui::white()),
                            )
                            .child("Rename")
                            .on_click(cx.listener(|this, _, _, cx| this.submit_rename_space(cx))),
                        ),
                )
                .into_any_element();
            overlays.push(popover::modal("rename-space-dialog", viewport, card));
        }

        if let Some((computer, space_id)) = self.delete_space_confirm.clone()
            && let Some(on) = self.row_computer(&computer, cx)
        {
            let (name, device, count) = {
                let state = on.source.read(cx);
                let space = state.space_row(&space_id);
                (
                    space
                        .map(|s| s.display_name().to_string())
                        .unwrap_or_else(|| "this project".into()),
                    space
                        .and_then(|s| state.device_name(&s.device_id))
                        .unwrap_or("its device")
                        .to_string(),
                    state.chats_in_space(&space_id).len(),
                )
            };
            let copy = if count == 1 {
                format!(
                    "Removing “{name}” permanently deletes its 1 session on {device}. This can’t be undone."
                )
            } else {
                format!(
                    "Removing “{name}” permanently deletes its {count} sessions on {device}. This can’t be undone."
                )
            };
            let card = popover::dialog_card(&theme)
                .child(popover::dialog_title(&theme, "Remove project?"))
                .child(div().mt(px(6.0)).child(popover::dialog_body(&theme, copy)))
                .child(
                    popover::dialog_footer(&theme)
                        .child(
                            popover::btn_ghost(
                                &theme,
                                &tr(cx, msg::common::cancel),
                                "delete-space-cancel",
                            )
                            .id("delete-space-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.delete_space_confirm = None;
                                cx.notify();
                            })),
                        )
                        .child(
                            popover::btn_danger(&theme, "Remove")
                                .id("delete-space-confirm")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_space(&on, space_id.clone(), cx)
                                })),
                        ),
                )
                .into_any_element();
            overlays.push(popover::modal("delete-space-dialog", viewport, card));
        }

        overlays
    }
}

/// Synthetic responses for the isolated native screenshot fixture only.
#[cfg(feature = "project-palette-fixture")]
impl Shell {
    pub fn fixture_project_responses(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("ZUSE_FIXTURE_BACKGROUND").is_some() {
            self.chat(cx)
                .composer()
                .read(cx)
                .pickers()
                .clone()
                .update(cx, |pickers, cx| pickers.fixture_model_catalog(cx));
        }
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        if flow.device.is_some() && !matches!(flow.drives, Loadable::Ready(_)) {
            flow.drives = Loadable::Ready(
                serde_json::from_value(serde_json::json!([
                    {"name":"Projects", "path":"/projects"},
                    {"name":"System", "path":"/"}
                ]))
                .unwrap(),
            );
            cx.notify();
        }
        if flow.step == ProjectStep::Folders && !matches!(flow.browser, Loadable::Ready(_)) {
            let path = flow
                .browser_path
                .clone()
                .unwrap_or_else(|| "/home/alex".into());
            if flow.browser_path.is_none() {
                flow.home = Some(path.clone());
            }
            let names = match path.as_str() {
                "/home/alex" => vec![
                    "Desktop",
                    "Documents",
                    "Downloads",
                    "Movies",
                    "Music",
                    "Pictures",
                    "Projects",
                    "Public",
                    "dotfiles",
                    "notes",
                    "sandbox",
                    "scratch",
                ],
                "/projects" | "/home/alex/Projects" => vec!["fieldnotes", "mobile-app", "website"],
                _ => vec!["assets", "docs", "src", "tests"],
            };
            flow.browser = Loadable::Ready(
                serde_json::from_value(serde_json::json!({
                    "path":path,
                    "entries":names.into_iter().map(|name| serde_json::json!({
                        "name":name,"isDir":true,"isRepo":name=="fieldnotes"
                    })).collect::<Vec<_>>()
                }))
                .unwrap(),
            );
            cx.notify();
        }
    }
}

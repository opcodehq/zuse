use crate::localization::message as tr;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Instant,
};
use zuse_i18n::messages as msg;

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, Context, Entity, Focusable, IntoElement, ListOffset, ListState, Render,
    ScrollHandle, SharedString, Subscription, Task, Window, div, list, prelude::*, px,
};
use zuse_protocol::pull_request_flows::{MergeQueueEntry, MergeService};
use zuse_protocol::{
    ChangeRequestFilter, ChangeRequestListItem, ChangeRequestMergeability, ChangeRequestPage,
    ChangeRequestReviewDecision, ChangeRequestState, Device,
};
use zuse_rpc::{RpcError, capability_errors, methods};

use zuse_protocol::change_request_assessment::{Blocker, CiState, Facts};
use zuse_viewport::privacy::SensitiveText;

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::icons::{self, icon};
use crate::popover;
use crate::pull_request_flows::MergeQueue;
use crate::settings::plugins::catalog_ui;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

const PR_PAGE_MAX_WIDTH: f32 = 768.0;
const PR_PAGE_HORIZONTAL_PADDING: f32 = 32.0;
const PR_TABLE_ROW_HEIGHT: f32 = 68.0;
/// Row titles lead the card, a step above the page's 12px body text.
pub(crate) const PR_ROW_TITLE_SIZE: f32 = 14.0;
/// Below this content width (the board beside an open pull request pane)
/// rows drop what the pane's detail already shows: the commit, the Draft
/// label the glyph carries, and the diff stats.
const PR_TIGHT_ROW_WIDTH: f32 = 420.0;
const PR_SCROLL_FADE_BAND: f32 = 24.0;
/// A stored first page younger than this is shown as is; an older one is
/// shown and refreshed from GitHub behind it.
const STORED_PAGE_FRESH: std::time::Duration = std::time::Duration::from_secs(60);
/// Every control in the board's header and filter rows shares one height.
const HEADER_CONTROL_HEIGHT: f32 = 28.0;
/// The search field matches the Plugins page's.
const PR_SEARCH_WIDTH: f32 = 224.0;

/// Where the loaded listing stands relative to everything GitHub matched.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Paging {
    next_cursor: Option<String>,
    total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PullRequestsPageError {
    CliUnavailable,
    CliOutdated,
    Authentication,
    RateLimited,
    Network,
    RemoteOffline(String),
    UpdateRequired(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PullRequestsLoadState {
    Idle,
    Loading,
    Ready,
    Failed(PullRequestsPageError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PullRequestSortField {
    Changes,
    Opened,
    Updated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortDirection {
    Ascending,
    Descending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PullRequestSort {
    field: PullRequestSortField,
    direction: SortDirection,
}

/// One row of the virtualized board: a group's header, one pull request in
/// it, or the paging footer. Only rows on screen are built each frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoardRow {
    Group {
        group: PullRequestGroup,
        count: usize,
        closed: bool,
        first: bool,
    },
    /// `index` into [`Board::items`]; `first`/`last` round the group's card.
    Item {
        index: usize,
        first: bool,
        last: bool,
    },
    /// `index` into [`Board::queue`].
    Queued {
        index: usize,
        first: bool,
        last: bool,
    },
    Footer,
}

/// The board's rows, rebuilt only when what they show changes.
struct Board {
    /// The sorted, searched list this board was built from. Held so its
    /// identity can't be reused by a later list while the board lives.
    sorted: Rc<Vec<ChangeRequestListItem>>,
    personal_view: PersonalView,
    stars: Vec<String>,
    collapsed: Vec<PullRequestGroup>,
    footer: bool,
    /// What is waiting to merge, listed first and not again below.
    queue: Vec<MergeQueueEntry>,
    /// Merged from the queue since `sorted` was read, so not listed.
    landed: Vec<String>,
    /// The pull requests shown after the personal view's filter.
    items: Rc<Vec<ChangeRequestListItem>>,
    rows: Vec<BoardRow>,
}

impl Board {
    /// What identifies a row across rebuilds, so scrolling keeps its place
    /// when pages arrive or groups collapse.
    fn row_key(&self, row: &BoardRow) -> Option<String> {
        Some(match row {
            BoardRow::Group { group, .. } => format!("group:{}", group.key()),
            BoardRow::Item { index, .. } => format!("item:{}", self.items.get(*index)?.url),
            BoardRow::Queued { index, .. } => format!("queue:{}", self.queue.get(*index)?.url),
            BoardRow::Footer => "footer".into(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PullRequestGroup {
    /// Waiting to merge, in the order they will.
    Queue,
    Attention,
    Review,
    Approved,
    Drafts,
    Merged,
    Closed,
}

impl PullRequestGroup {
    const ALL: [Self; 6] = [
        Self::Attention,
        Self::Review,
        Self::Approved,
        Self::Drafts,
        Self::Merged,
        Self::Closed,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::Queue => "Merge queue",
            Self::Attention => "Needs attention",
            Self::Review => "Awaiting review",
            Self::Approved => "Approved",
            Self::Drafts => "Drafts",
            Self::Merged => "Merged",
            Self::Closed => "Closed",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Attention => "attention",
            Self::Review => "review",
            Self::Approved => "approved",
            Self::Drafts => "drafts",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }
}

fn request_group(item: &ChangeRequestListItem) -> PullRequestGroup {
    match item.state {
        ChangeRequestState::Merged => return PullRequestGroup::Merged,
        ChangeRequestState::Closed => return PullRequestGroup::Closed,
        ChangeRequestState::Open => {}
    }
    let assessment = Facts::from_item(item).assess();
    if item.is_draft {
        PullRequestGroup::Drafts
    } else if !assessment.blockers.is_empty() || !assessment.attention.is_empty() {
        PullRequestGroup::Attention
    } else if item.review_decision == ChangeRequestReviewDecision::Approved {
        PullRequestGroup::Approved
    } else {
        PullRequestGroup::Review
    }
}

fn request_glyph(item: &ChangeRequestListItem) -> &'static str {
    if item.state == ChangeRequestState::Merged {
        icons::GIT_MERGE
    } else if item.state == ChangeRequestState::Closed {
        icons::PULL_REQUEST_CLOSED
    } else if item.is_draft {
        icons::PULL_REQUEST_DRAFT
    } else {
        icons::PULL_REQUEST
    }
}

fn request_color(item: &ChangeRequestListItem, theme: &Theme) -> gpui::Hsla {
    if item.state == ChangeRequestState::Merged {
        theme.merged()
    } else if item.state == ChangeRequestState::Closed {
        theme.danger
    } else if item.is_draft {
        theme.text_muted
    } else if item.mergeability == ChangeRequestMergeability::Conflicting {
        theme.danger
    } else if item.review_decision == ChangeRequestReviewDecision::ChangesRequested {
        theme.warning
    } else {
        theme.success
    }
}

fn matches_query(item: &ChangeRequestListItem, query: &str) -> bool {
    let text = format!(
        "{} {} #{} {} {}",
        item.title,
        item.repository,
        item.number,
        status_description(item),
        item.author.login
    )
    .to_lowercase();
    query
        .split_whitespace()
        .all(|word| text.contains(&word.to_lowercase()))
}

impl PullRequestSort {
    const DEFAULT: Self = Self {
        field: PullRequestSortField::Updated,
        direction: SortDirection::Descending,
    };
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum PersonalView {
    #[default]
    Everything,
    NeedsYou,
    Starred,
}

/// Stable across devices and remote spellings; stars are local preferences.
pub(crate) fn star_key(url: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(url) else {
        return url.trim_end_matches('/').to_ascii_lowercase();
    };
    parsed.set_fragment(None);
    parsed.set_query(None);
    let path = parsed.path().trim_end_matches('/').to_owned();
    parsed.set_path(&path);
    parsed.to_string().to_ascii_lowercase()
}

pub(crate) fn star_button(url: &str, theme: &Theme, cx: &gpui::App) -> gpui::Stateful<gpui::Div> {
    let key = star_key(url);
    let starred = crate::settings::current(cx)
        .pull_request_stars
        .contains(&key);
    let label = if starred {
        "Unstar pull request"
    } else {
        "Star pull request"
    };
    div()
        .id(SharedString::from(format!("pr-star-{key}")))
        .debug_selector(|| "pr-star".into())
        .role(gpui::Role::Button)
        .aria_label(label)
        .aria_toggled(if starred {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .tab_index(0)
        .size(px(28.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .hover(|style| style.bg(theme.glass_hover()))
        .tooltip(widgets::text_tooltip(label))
        .child(
            icon(if starred {
                icons::STAR_BOLD
            } else {
                icons::STAR
            })
            .size(px(14.0))
            .text_color(if starred {
                theme.warning
            } else {
                theme.text_muted
            }),
        )
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            toggle_star(&key, cx);
        })
}

pub(crate) fn is_starred(url: &str, cx: &gpui::App) -> bool {
    crate::settings::current(cx)
        .pull_request_stars
        .contains(&star_key(url))
}

pub(crate) fn toggle_star(key: &str, cx: &mut gpui::App) {
    if crate::settings::update(crate::settings::SavePolicy::Debounced, cx, |settings| {
        if settings.pull_request_stars.iter().any(|value| value == key) {
            settings.pull_request_stars.retain(|value| value != key);
        } else {
            settings.pull_request_stars.push(key.to_owned());
        }
    }) {
        cx.refresh_windows();
    }
}

/// Repository-scoped dashboard with lazy, cached relationship filters.
pub struct PullRequestsPage {
    state: Entity<AppState>,
    /// Extra room above the header while the sidebar is closed and the
    /// titlebar's controls sit over the page's top edge (0 while it's open).
    header_inset: f32,
    search: Entity<ComposerInput>,
    query: String,
    repository_input: Entity<ComposerInput>,
    repository: Option<String>,
    initial_scope_attempted: bool,
    initial_scope_task: Option<Task<()>>,
    resolving_project: Option<ProjectRef>,
    project_repositories: HashMap<ProjectRef, String>,
    project_icons: crate::shell::project_icon::ProjectIcons,
    /// The project the board was last opened from. Opening it from another
    /// project follows that project; an explicit choice stands until then.
    seen_context: Option<ProjectRef>,
    _repository_events: Subscription,
    snapshots: Vec<(
        (Option<String>, String, ChangeRequestFilter),
        Vec<ChangeRequestListItem>,
        Instant,
        Paging,
    )>,
    paging: Paging,
    /// The route that issued `paging`'s cursor. A cursor carries its
    /// viewer (`author:@me` resolves on the engine that ran the query), so
    /// a later page only continues on the same route.
    paging_route: Option<crate::state::PullRequestRoute>,
    /// The next page, while it loads; `None` when idle.
    more_task: Option<Task<()>>,
    more_error: Option<PullRequestsPageError>,
    /// The current refresh failure was already toasted.
    refresh_error_shown: bool,
    selected_url: Option<String>,
    collapsed_groups: HashSet<PullRequestGroup>,
    /// The virtualized results list and the rows it shows.
    board_list: ListState,
    board: Option<Rc<Board>>,
    /// The results render through `board_list` this frame (not an empty,
    /// error or skeleton state), so the rail reads the list's geometry.
    board_list_active: bool,
    /// The repository's merge queue, the first group of the results.
    merge_queue: Entity<MergeQueue>,
    _merge_queue: Subscription,
    /// How many wait to merge here.
    queued: usize,
    _search_events: Subscription,
    /// `None` keeps local calls direct; a value is forwarded by the relay.
    target_device: Option<String>,
    items: Vec<ChangeRequestListItem>,
    view_items: Option<Rc<Vec<ChangeRequestListItem>>>,
    sort: PullRequestSort,
    filter: ChangeRequestFilter,
    personal_view: PersonalView,
    /// Explicit choices and settled defaults survive visits.
    automatic_filter: bool,
    scope_filters: Vec<((Option<String>, String), ChangeRequestFilter)>,
    load_state: PullRequestsLoadState,
    last_loaded_at: Option<Instant>,
    /// Whether the first page bypassed the engine's cache.
    refreshed: bool,
    generation: u64,
    request_task: Option<Task<()>>,
    visible: bool,
    scroll: widgets::PageScroll,
    content_width: Option<f32>,
    device_menu: popover::Popup<()>,
    sort_menu: popover::Popup<()>,
    repository_menu: popover::Popup<()>,
    repository_scroll: widgets::PageScroll,
    /// Menu triggers, so a menu closed from the keyboard hands focus back.
    repository_focus: gpui::FocusHandle,
    sort_focus: gpui::FocusHandle,
    device_focus: gpui::FocusHandle,
    /// The current option of an open sort or device menu, so a menu opened
    /// from the keyboard starts there and Tab walks its options.
    option_focus: gpui::FocusHandle,
    return_focus: Option<gpui::FocusHandle>,
    _observe: Subscription,
}

impl PullRequestsPage {
    pub(crate) fn preview(&self, url: &str) -> Option<ChangeRequestListItem> {
        self.items.iter().find(|item| item.url == url).cloned()
    }

    pub(crate) fn select_url(&mut self, url: Option<String>, cx: &mut Context<Self>) {
        self.selected_url = url;
        cx.notify();
    }
    pub(crate) fn target_device(&self) -> Option<String> {
        self.target_device.clone()
    }

    fn scroll_to_top(&mut self) {
        self.scroll.scroll.set_offset(gpui::Point::default());
        self.board_list.scroll_to(ListOffset::default());
    }

    /// The board's rows for the current list, view, stars and collapsed
    /// groups. Rebuilt only when one of those changes; the list state is
    /// spliced so the row at the top of the viewport stays put.
    fn board(&mut self, cx: &mut Context<Self>) -> Rc<Board> {
        let sorted = self
            .view_items
            .get_or_insert_with(|| {
                let mut items: Vec<_> = self
                    .items
                    .iter()
                    .filter(|item| matches_query(item, &self.query))
                    .cloned()
                    .collect();
                sort_pull_requests(&mut items, self.sort);
                Rc::new(items)
            })
            .clone();
        let stars = crate::settings::current(cx).pull_request_stars;
        let mut collapsed: Vec<_> = self.collapsed_groups.iter().copied().collect();
        collapsed.sort_by_key(|group| group.key());
        let footer = self.paging.next_cursor.is_some();
        let queue = self.waiting(cx);
        let landed: Vec<_> = sorted
            .iter()
            .filter(|item| self.landed(item, cx))
            .map(|item| item.url.clone())
            .collect();
        if let Some(board) = &self.board
            && Rc::ptr_eq(&board.sorted, &sorted)
            && board.personal_view == self.personal_view
            && board.stars == stars
            && board.collapsed == collapsed
            && board.footer == footer
            && board.queue == queue
            && board.landed == landed
        {
            return board.clone();
        }
        let items: Vec<_> = sorted
            .iter()
            .filter(|item| match self.personal_view {
                PersonalView::Everything => true,
                PersonalView::NeedsYou => !Facts::from_item(item).assess().attention.is_empty(),
                PersonalView::Starred => stars.contains(&star_key(&item.url)),
            })
            .filter(|item| queue.iter().all(|entry| entry.url != item.url))
            .filter(|item| !landed.contains(&item.url))
            .cloned()
            .collect();
        let groups: Vec<_> = items.iter().map(request_group).collect();
        let mut rows = Vec::new();
        if !queue.is_empty() {
            let closed = collapsed.contains(&PullRequestGroup::Queue);
            rows.push(BoardRow::Group {
                group: PullRequestGroup::Queue,
                count: queue.len(),
                closed,
                first: true,
            });
            if !closed {
                rows.extend((0..queue.len()).map(|index| BoardRow::Queued {
                    index,
                    first: index == 0,
                    last: index + 1 == queue.len(),
                }));
            }
        }
        for group in PullRequestGroup::ALL {
            let members: Vec<_> = (0..items.len())
                .filter(|index| groups[*index] == group)
                .collect();
            if members.is_empty() {
                continue;
            }
            let closed = collapsed.contains(&group);
            rows.push(BoardRow::Group {
                group,
                count: members.len(),
                closed,
                first: rows.is_empty(),
            });
            if !closed {
                let last = members.len() - 1;
                rows.extend(
                    members
                        .into_iter()
                        .enumerate()
                        .map(|(n, index)| BoardRow::Item {
                            index,
                            first: n == 0,
                            last: n == last,
                        }),
                );
            }
        }
        if footer && !rows.is_empty() {
            rows.push(BoardRow::Footer);
        }
        let board = Rc::new(Board {
            sorted,
            personal_view: self.personal_view,
            stars,
            collapsed,
            footer,
            queue,
            landed,
            items: Rc::new(items),
            rows,
        });
        let previous = self.board.replace(board.clone());
        let unchanged = previous.as_ref().is_some_and(|previous| {
            previous.rows.len() == board.rows.len()
                && previous
                    .rows
                    .iter()
                    .zip(&board.rows)
                    .all(|(old, new)| previous.row_key(old) == board.row_key(new) && old == new)
        });
        if !unchanged {
            let top = self.board_list.logical_scroll_top();
            // At the very top there is nothing to hold, and rows that arrive
            // above, like the merge queue, should be seen.
            let at_top = top.item_ix == 0 && top.offset_in_item <= px(0.0);
            let anchor = previous
                .as_ref()
                .filter(|_| !at_top)
                .and_then(|previous| previous.rows.get(top.item_ix).map(|row| (previous, row)))
                .and_then(|(previous, row)| previous.row_key(row));
            self.board_list
                .splice(0..self.board_list.item_count(), board.rows.len());
            // Always land explicitly: a splice shifts a scroll position at or
            // past the replaced range by the rows it inserts, so a list that
            // was empty (position 0) would otherwise jump to its end.
            let landing = anchor
                .and_then(|anchor| {
                    board
                        .rows
                        .iter()
                        .position(|row| board.row_key(row).as_ref() == Some(&anchor))
                })
                .map_or(ListOffset::default(), |index| ListOffset {
                    item_ix: index,
                    offset_in_item: top.offset_in_item,
                });
            self.board_list.scroll_to(landing);
        }
        board
    }
    /// What is waiting to merge, where open pull requests are listed. A search
    /// or a personal view lists only what it picks, so the queue steps aside.
    fn waiting(&self, cx: &gpui::App) -> Vec<MergeQueueEntry> {
        match &self.repository {
            Some(repository)
                if self.query.is_empty()
                    && self.personal_view == PersonalView::Everything
                    && matches!(
                        self.filter,
                        ChangeRequestFilter::All | ChangeRequestFilter::AllStates
                    ) =>
            {
                self.merge_queue.read(cx).waiting(repository)
            }
            _ => Vec::new(),
        }
    }

    /// Merged from the queue since the open ones were read.
    fn landed(&self, item: &ChangeRequestListItem, cx: &gpui::App) -> bool {
        self.filter == ChangeRequestFilter::All && self.merge_queue.read(cx).merged(&item.url)
    }

    /// The shell's titlebar clearance for the header, eased with the sidebar.
    pub(crate) fn set_header_inset(&mut self, inset: f32, cx: &mut Context<Self>) {
        if (self.header_inset - inset).abs() > 0.01 {
            self.header_inset = inset;
            cx.notify();
        }
    }

    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        // The transcript's pattern: a virtualized list that tells the view
        // when it scrolls, so the floating rail can follow.
        let board_list = ListState::new(0, gpui::ListAlignment::Top, px(800.0))
            .with_uniform_item_height(px(PR_TABLE_ROW_HEIGHT));
        let weak = cx.entity().downgrade();
        board_list.set_scroll_handler(move |_, _, cx| {
            weak.update(cx, |_: &mut Self, cx| cx.notify()).ok();
        });
        let search = cx.new(|cx| {
            ComposerInput::with_context("Search pull requests", "PaletteSearch", cx)
                .with_text_metrics(crate::typography::TEXT_XS, 16.0)
                .with_accessibility_role(gpui::Role::SearchInput)
                .with_single_line()
                .with_tab_stop()
        });
        let search_events = cx.subscribe(&search, |page: &mut Self, input, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                page.query = input.read(cx).text().to_string();
                page.view_items = None;
                page.scroll_to_top();
                page.collapsed_groups.clear();
                cx.notify();
            }
        });
        let repository_input = cx.new(|cx| {
            // The pickers' search metrics: no override, so the text and
            // placeholder match every other search row.
            ComposerInput::with_context("owner/repository", "PaletteSearch", cx)
                .with_single_line()
                .with_tab_stop()
        });
        let repository_events =
            cx.subscribe(
                &repository_input,
                |page: &mut Self, _, event, cx| match event {
                    ComposerInputEvent::Submitted => {
                        page.return_focus = Some(page.repository_focus.clone());
                        page.select_repository(cx);
                    }
                    ComposerInputEvent::Edited => {
                        page.cancel_project_detection();
                        cx.notify();
                    }
                    _ => {}
                },
            );
        let observe = cx.observe(&state, |page, _, cx| {
            if page.visible {
                page.reconcile_target_device(cx);
                page.initialize_repository(cx);
                cx.notify();
            }
        });
        let merge_queue = cx.new(|_| MergeQueue::new(state.clone()));
        let queue_changes = cx.observe(&merge_queue, |page: &mut Self, queue, cx| {
            let waiting = page
                .repository
                .as_deref()
                .map_or(0, |repository| queue.read(cx).waiting(repository).len());
            // One merged or left, and others may have moved with it.
            if std::mem::replace(&mut page.queued, waiting) > waiting && page.visible {
                page.refresh(cx);
            }
            cx.notify();
        });
        let mut page = Self {
            header_inset: 0.0,
            merge_queue,
            _merge_queue: queue_changes,
            queued: 0,
            state,
            search,
            query: String::new(),
            repository_input,
            repository: None,
            initial_scope_attempted: false,
            initial_scope_task: None,
            resolving_project: None,
            project_repositories: HashMap::new(),
            project_icons: Default::default(),
            seen_context: None,
            _repository_events: repository_events,
            snapshots: Vec::new(),
            paging: Paging::default(),
            paging_route: None,
            more_task: None,
            more_error: None,
            refresh_error_shown: false,
            selected_url: None,
            collapsed_groups: HashSet::new(),
            board_list,
            board: None,
            board_list_active: false,
            _search_events: search_events,
            target_device: None,
            items: Vec::new(),
            view_items: None,
            sort: PullRequestSort::DEFAULT,
            filter: ChangeRequestFilter::All,
            personal_view: PersonalView::Everything,
            automatic_filter: true,
            scope_filters: Vec::new(),
            load_state: PullRequestsLoadState::Idle,
            last_loaded_at: None,
            refreshed: false,
            generation: 0,
            request_task: None,
            // The entity is created lazily only while this route is active.
            visible: true,
            scroll: widgets::PageScroll::default(),
            content_width: None,
            device_menu: popover::Popup::default(),
            sort_menu: popover::Popup::default(),
            repository_menu: popover::Popup::default(),
            repository_scroll: widgets::PageScroll::default(),
            repository_focus: cx.focus_handle().tab_stop(true),
            sort_focus: cx.focus_handle().tab_stop(true),
            device_focus: cx.focus_handle().tab_stop(true),
            option_focus: cx.focus_handle().tab_stop(true),
            return_focus: None,
            _observe: observe,
        };
        page.initialize_repository(cx);
        page
    }

    /// Pick the board's repository without asking: the project it was opened
    /// from (sidebar project, else the open session's), else the repository
    /// viewed last, else the most recently active local Git project.
    fn initialize_repository(&mut self, cx: &mut Context<Self>) {
        if self.repository.is_some() || self.initial_scope_attempted || !self.visible {
            return;
        }
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        let saved = crate::settings::current(cx);
        let context = match context_project(state, saved.space_filter.as_deref()) {
            // Wait for the project's first frame, rather than pinning a stale scope.
            ContextProject::Waiting => return,
            ContextProject::Project(project) => Some(project),
            ContextProject::None => None,
        };
        let local = state
            .local_device_id
            .clone()
            .unwrap_or_else(|| engine.engine_info().device_id.clone());
        let fallback = saved
            .last_pull_request_repository
            .filter(|repo| valid_repository_filter(repo))
            .map(|repo| (repo, saved.last_pull_request_device));
        let candidates =
            match &context {
                Some(project) => {
                    let mut candidates = vec![project.clone()];
                    if let Some(space) = state.spaces.iter().find(|space| {
                        space.path == project.path && space.device_id == project.device
                    }) {
                        candidates.extend(
                            state
                                .project_members(space)
                                .into_iter()
                                .filter(|space| space.git_detected)
                                .map(|space| ProjectRef {
                                    path: space.path.clone(),
                                    device: space.device_id.clone(),
                                })
                                .filter(|candidate| candidate != project),
                        );
                    }
                    candidates.truncate(4);
                    candidates
                }
                None if fallback.is_some() => Vec::new(),
                None => recent_git_projects(state, &local),
            };
        self.seen_context = context;
        if candidates.is_empty() {
            if let Some((repo, target)) = fallback {
                self.apply_initial_repository(repo, target, cx);
            }
            return;
        }
        let explicit_context = self.seen_context.is_some();
        self.initial_scope_attempted = true;
        self.load_state = PullRequestsLoadState::Loading;
        self.initial_scope_task = Some(cx.spawn(async move |this, cx| {
            let mut discovery_failed = false;
            let mut found = None;
            for project in candidates {
                let target = (project.device != local).then(|| project.device.clone());
                let mut params = params_for_target(target.as_deref());
                params["cwd"] = project.path.clone().into();
                let request = engine.client().call(methods::GET_CHANGE_REQUEST_REPOSITORY, params);
                let deadline = cx.background_executor().timer(std::time::Duration::from_secs(3));
                futures::pin_mut!(request, deadline);
                let result = match futures::future::select(request, deadline).await {
                    futures::future::Either::Left((result, _)) => result,
                    futures::future::Either::Right(_) => Err(RpcError::Failed("Repository detection timed out".into())),
                };
                discovery_failed |= result.is_err();
                if let Some(repository) = result
                    .ok()
                    .and_then(|value| serde_json::from_value::<Option<String>>(value).ok())
                    .flatten()
                    .filter(|repo| valid_repository_filter(repo))
                {
                    found = Some((repository, target, project));
                    break;
                }
            }
            let _ = this.update(cx, |page, cx| {
                page.initial_scope_task = None;
                // User selection cancels this task; never override their scope.
                if page.repository.is_some() {
                    return;
                }
                page.load_state = PullRequestsLoadState::Idle;
                let found = found.map(|(repo, target, project)| {
                    page.project_repositories.insert(project, repo.clone());
                    (repo, target)
                });
                if let Some((repo, target)) = found.or(fallback) {
                    page.apply_initial_repository(repo, target, cx);
                } else if discovery_failed && explicit_context {
                    crate::toast::error(cx, "Couldn’t detect this project’s repository. Choose a repository to continue.");
                }
                cx.notify();
            });
        }));
    }

    /// Opened from a different project than last time: show that project's
    /// pull requests instead of whatever the board held.
    fn follow_context(&mut self, cx: &mut Context<Self>) {
        if self.repository.is_none() {
            return;
        }
        let saved = crate::settings::current(cx);
        let ContextProject::Project(project) =
            context_project(self.state.read(cx), saved.space_filter.as_deref())
        else {
            return;
        };
        if self.seen_context.as_ref() == Some(&project) {
            return;
        }
        self.cancel_project_detection();
        self.repository = None;
        self.automatic_filter = true;
        self.initial_scope_task = None;
        self.initial_scope_attempted = false;
        self.reset_for_target(self.target_device.clone(), cx);
    }

    fn apply_initial_repository(
        &mut self,
        repository: String,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.target_device = target;
        self.repository_input
            .update(cx, |input, cx| input.set_text(&repository, cx));
        self.select_repository(cx);
    }

    pub(crate) fn on_project_scope_changed(&mut self, cx: &mut Context<Self>) {
        self.cancel_project_detection();
        if self.visible {
            self.follow_context(cx);
        }
        if self.repository.is_none() {
            self.initial_scope_task = None;
            self.initial_scope_attempted = false;
            self.load_state = PullRequestsLoadState::Idle;
            self.initialize_repository(cx);
            cx.notify();
        }
    }

    /// Called whenever shell navigation makes the already-owned entity visible again.
    pub fn on_visible(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        self.reconcile_target_device(cx);
        // Returning from the same project reuses the board as it was.
        self.follow_context(cx);
        self.initialize_repository(cx);
        cx.notify();
    }

    /// Keep the retained route entity dormant while another outlet is active.
    pub fn on_hidden(&mut self) {
        self.cancel_project_detection();
        self.visible = false;
        self.sort_menu = popover::Popup::default();
        self.repository_menu = popover::Popup::default();
        if self.initial_scope_task.take().is_some() {
            self.initial_scope_attempted = false;
            self.load_state = PullRequestsLoadState::Idle;
        }
    }

    fn close_device_menu(&mut self, cx: &mut Context<Self>) {
        if self.device_menu.begin_close() {
            popover::reap_popup(cx, |page: &mut Self| &mut page.device_menu);
            cx.notify();
        }
    }

    fn set_target_device(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        self.cancel_project_detection();
        self.close_device_menu(cx);
        if self.target_device == target {
            return;
        }

        self.initial_scope_task = None;
        self.initial_scope_attempted = true;
        self.reset_for_target(target, cx);
        cx.notify();
    }

    fn reset_for_target(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.request_task = None;
        self.target_device = target;
        let remembered = self.repository.as_ref().and_then(|repository| {
            self.scope_filters
                .iter()
                .find(|((target, repo), _)| {
                    target == &self.target_device && repo.eq_ignore_ascii_case(repository)
                })
                .map(|(_, filter)| *filter)
        });
        self.automatic_filter = remembered.is_none();
        self.set_filter(remembered.unwrap_or(ChangeRequestFilter::All), cx);
        self.collapsed_groups.clear();
        self.items.clear();
        self.paging = Paging::default();
        self.paging_route = None;
        self.more_task = None;
        self.more_error = None;
        self.view_items = None;
        self.load_state = PullRequestsLoadState::Idle;
        self.last_loaded_at = None;
        self.scroll_to_top();
        self.restore_snapshot();
    }

    fn restore_snapshot(&mut self) {
        let Some(repository) = &self.repository else {
            return;
        };
        if let Some(index) = self
            .snapshots
            .iter()
            .position(|((target, repo, filter), ..)| {
                target == &self.target_device
                    && repo.eq_ignore_ascii_case(repository)
                    && filter == &self.filter
            })
        {
            let snapshot = self.snapshots.remove(index);
            self.items = snapshot.1.clone();
            self.last_loaded_at = Some(snapshot.2);
            self.paging = snapshot.3.clone();
            self.paging_route = None;
            self.load_state = PullRequestsLoadState::Ready;
            self.snapshots.push(snapshot);
        }
    }

    fn select_repository(&mut self, cx: &mut Context<Self>) {
        self.cancel_project_detection();
        let repository = self
            .repository_input
            .read(cx)
            .text()
            .trim()
            .to_ascii_lowercase();
        if !valid_repository_filter(&repository) {
            crate::toast::error(cx, "Enter a repository as owner/name.");
            cx.notify();
            return;
        }
        self.close_repository_menu(cx);
        self.initial_scope_task = None;
        self.initial_scope_attempted = true;
        let saved_repository = repository.clone();
        let saved_device = self.target_device.clone();
        crate::settings::update(crate::settings::SavePolicy::Debounced, cx, |settings| {
            settings.last_pull_request_repository = Some(saved_repository);
            settings.last_pull_request_device = saved_device;
        });
        // GitHub's casing, adopted after a load, names the same repository.
        if !self
            .repository
            .as_deref()
            .is_some_and(|current| current.eq_ignore_ascii_case(&repository))
        {
            let unscoped_choice = self.repository.is_none() && !self.automatic_filter;
            self.repository = Some(repository);
            if unscoped_choice {
                self.remember_filter(self.filter);
            }
            self.reset_for_target(self.target_device.clone(), cx);
        }
        if self.last_loaded_at.is_none() {
            self.load(false, cx);
        }
        cx.notify();
    }

    /// Heal a selected remote that is no longer present in an authoritative
    /// device frame. The local row proves the frame has landed, so the empty
    /// pre-sync list cannot accidentally discard a valid remote selection.
    fn reconcile_target_device(&mut self, cx: &mut Context<Self>) -> bool {
        let normalized = {
            let state = self.state.read(cx);
            normalized_target_device(
                self.target_device.as_deref(),
                &state.devices,
                state.local_device_id.as_deref(),
            )
        };
        if normalized == self.target_device {
            return false;
        }
        self.cancel_project_detection();
        self.close_device_menu(cx);
        self.reset_for_target(normalized, cx);
        true
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.repository.is_none() && self.initial_scope_task.is_none() {
            self.initial_scope_attempted = false;
            self.initialize_repository(cx);
        }
        if !matches!(self.load_state, PullRequestsLoadState::Loading) {
            self.load(true, cx);
        }
    }

    fn select_filter(&mut self, filter: ChangeRequestFilter, cx: &mut Context<Self>) {
        self.close_sort_menu(cx);
        self.automatic_filter = false;
        self.remember_filter(filter);
        if self.filter == filter {
            return;
        }
        self.set_filter(filter, cx);
        if self.repository.is_none() {
            cx.notify();
            return;
        }
        self.reset_for_target(self.target_device.clone(), cx);
        if self.last_loaded_at.is_none() {
            self.load(false, cx);
        }
        cx.notify();
    }

    fn remember_filter(&mut self, filter: ChangeRequestFilter) {
        let Some(repository) = self.repository.clone() else {
            return;
        };
        self.scope_filters.retain(|((target, repo), _)| {
            target != &self.target_device || !repo.eq_ignore_ascii_case(&repository)
        });
        self.scope_filters
            .push(((self.target_device.clone(), repository), filter));
        if self.scope_filters.len() > 12 {
            self.scope_filters.remove(0);
        }
    }

    fn set_filter(&mut self, filter: ChangeRequestFilter, _cx: &mut Context<Self>) {
        self.filter = filter;
    }

    fn close_repository_menu(&mut self, cx: &mut Context<Self>) {
        self.cancel_project_detection();
        if self.repository_menu.begin_close() {
            popover::reap_popup(cx, |page: &mut Self| &mut page.repository_menu);
            cx.notify();
        }
    }

    fn cancel_project_detection(&mut self) {
        if self.resolving_project.take().is_some() {
            self.initial_scope_task = None;
            if self.repository.is_none() {
                self.load_state = PullRequestsLoadState::Idle;
            }
        }
    }

    fn select_project(&mut self, path: String, device: String, cx: &mut Context<Self>) {
        self.cancel_project_detection();
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            crate::toast::error(cx, "Connect to a device to open its project repository.");
            cx.notify();
            return;
        };
        if !state.device_online(&device, Utc::now()) {
            crate::toast::error(
                cx,
                "This device is offline. Reconnect it to open the project.",
            );
            cx.notify();
            return;
        }
        let local = state
            .local_device_id
            .as_deref()
            .unwrap_or(&engine.engine_info().device_id);
        let target = (device != local).then(|| device.clone());
        let project = ProjectRef { path, device };
        let mut params = params_for_target(target.as_deref());
        params["cwd"] = project.path.clone().into();
        self.initial_scope_attempted = true;
        self.project_repositories.remove(&project);
        self.resolving_project = Some(project.clone());
        self.initial_scope_task = Some(cx.spawn(async move |this, cx| {
            let request = engine
                .client()
                .call(methods::GET_CHANGE_REQUEST_REPOSITORY, params);
            let deadline = cx
                .background_executor()
                .timer(std::time::Duration::from_secs(3));
            futures::pin_mut!(request, deadline);
            let repository = match futures::future::select(request, deadline).await {
                futures::future::Either::Left((Ok(value), _)) => {
                    serde_json::from_value::<Option<String>>(value)
                        .map_err(|_| "The device returned an unreadable repository. Try again.")
                        .and_then(|repo| repo.filter(|repo| valid_repository_filter(repo))
                            .ok_or("This project has no GitHub remote. Enter owner/repository to open it directly."))
                }
                futures::future::Either::Left((Err(_), _)) => Err("Couldn’t read this project’s repository. Check the device connection and try again."),
                futures::future::Either::Right(_) => Err("Repository detection timed out. Try again or enter owner/repository."),
            };
            let _ = this.update(cx, |page, cx| {
                if page.resolving_project.as_ref() != Some(&project) {
                    return;
                }
                page.initial_scope_task = None;
                page.resolving_project = None;
                match repository {
                    Ok(repository) => {
                        page.project_repositories.insert(project, repository.clone());
                        if page.target_device != target {
                            page.reset_for_target(target.clone(), cx);
                        }
                        page.return_focus = Some(page.repository_focus.clone());
                        page.apply_initial_repository(repository, target, cx);
                    }
                    Err(error) => crate::toast::error(cx, error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn project_is_selected(&self, project: &ProjectRef, local: Option<&str>) -> bool {
        self.target_device.as_deref().or(local) == Some(project.device.as_str())
            && self.project_repositories.get(project).is_some_and(|repo| {
                self.repository
                    .as_ref()
                    .is_some_and(|current| current.eq_ignore_ascii_case(repo))
            })
    }

    fn recent_repositories(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.repository
            .iter()
            .chain(
                self.snapshots
                    .iter()
                    .rev()
                    .filter(|((target, _, _), ..)| target == &self.target_device)
                    .map(|((_, repo, _), ..)| repo),
            )
            .filter(|repo| seen.insert(repo.to_ascii_lowercase()))
            .take(5)
            .cloned()
            .collect()
    }

    fn render_repository_menu(
        &mut self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The repository's own name; its owner shows as the avatar beside it
        // and in the tooltip.
        let full_label = self.repository.clone();
        let label = self
            .repository
            .clone()
            .map(|repo| {
                repo.split_once('/')
                    .map_or(repo.clone(), |(_, name)| name.to_owned())
            })
            .unwrap_or_else(|| {
                if self.initial_scope_task.is_some() {
                    "Detecting repository…".into()
                } else {
                    "Choose repository".into()
                }
            });
        let (projects, local, profile, selected_space) = {
            let state = self.state.read(cx);
            let local = state.local_device_id.clone().or_else(|| {
                state
                    .engine()
                    .map(|engine| engine.engine_info().device_id.clone())
            });
            let projects: Vec<_> = if self.repository_menu.get().is_some() {
                state.projects()
            } else {
                Vec::new()
            }
            .into_iter()
            .filter_map(|members| {
                let name = state
                    .representative_space(members[0])
                    .display_name()
                    .to_owned();
                let checkouts: Vec<_> = members
                    .into_iter()
                    .filter(|space| space.git_detected)
                    .map(|space| {
                        (
                            space.clone(),
                            state
                                .device_name(&space.device_id)
                                .unwrap_or("This device")
                                .to_owned(),
                            state.device_online(&space.device_id, Utc::now()),
                        )
                    })
                    .collect();
                (!checkouts.is_empty()).then_some((name, checkouts))
            })
            .collect();
            let profile = match &state.auth {
                Some(zuse_protocol::AuthState::SignedIn { user, org_id }) => {
                    Some(format!("{}:{org_id:?}", user.id))
                }
                _ => None,
            };
            let selected_space = state
                .spaces
                .iter()
                .find(|space| {
                    space.git_detected
                        && self.project_is_selected(
                            &ProjectRef {
                                path: space.path.clone(),
                                device: space.device_id.clone(),
                            },
                            local.as_deref(),
                        )
                })
                .cloned();
            (projects, local, profile, selected_space)
        };
        let trigger_icon = match owner_avatar_url(self.repository.as_deref()) {
            Some(url) => avatar_tile(url, &label, theme),
            None => match selected_space.as_ref() {
                Some(space) => div()
                    .size(px(16.0))
                    .flex_none()
                    .child(self.project_icons.render(
                        &self.state,
                        Some(space),
                        profile.clone(),
                        false,
                        cx,
                    ))
                    .into_any_element(),
                None => icon(icons::FOLDER_WITH_FILES)
                    .size(px(14.0))
                    .text_color(theme.text_muted)
                    .into_any_element(),
            },
        };
        let mut trigger =
            crate::surface_chrome::tab("pr-repository", self.repository_menu.is_open(), theme)
                .debug_selector(|| "pr-repository".into())
                .h(px(HEADER_CONTROL_HEIGHT))
                .px(px(10.0))
                .gap(px(6.0))
                .rounded(px(7.0))
                .bg(catalog_ui::control_fill(theme))
                .max_w(px(240.0))
                .min_w_0()
                .flex_shrink(1.0)
                .text_size(crate::typography::text_xs())
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .aria_label(format!(
                    "Repository: {}",
                    full_label.as_deref().unwrap_or(&label)
                ))
                .aria_expanded(self.repository_menu.is_open())
                .track_focus(&self.repository_focus)
                .tooltip(widgets::text_tooltip(
                    full_label.clone().unwrap_or_else(|| label.clone()),
                ))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|page, _, _, _| page.repository_menu.note_trigger_press()),
                )
                .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" && page.repository_menu.is_open() {
                        cx.stop_propagation();
                        page.return_focus = Some(page.repository_focus.clone());
                        page.close_repository_menu(cx);
                    }
                }))
                .on_click(cx.listener(|page, event, window, cx| {
                    cx.stop_propagation();
                    let open = if matches!(event, gpui::ClickEvent::Keyboard(_)) {
                        page.repository_menu.is_open()
                    } else {
                        page.repository_menu.take_press_was_open()
                    };
                    if open {
                        page.close_repository_menu(cx);
                    } else {
                        page.repository_scroll.reset();
                        // Start from an empty search: the current repository
                        // is already the trigger's label.
                        page.repository_input
                            .update(cx, |input, cx| input.set_text("", cx));
                        page.repository_menu.open(());
                        window.focus(&page.repository_input.read(cx).focus_handle(cx), cx);
                    }
                    cx.notify();
                }))
                .child(trigger_icon)
                .child(div().min_w_0().truncate().child(label))
                .child(
                    icon(icons::ALT_ARROW_DOWN)
                        .size(px(12.0))
                        .text_color(theme.text_muted),
                );
        if self.repository_menu.get().is_some() {
            // What's typed narrows both lists; a full owner/name opens.
            let query = self
                .repository_input
                .read(cx)
                .text()
                .trim()
                .to_ascii_lowercase();
            let matches =
                |text: &str| query.is_empty() || text.to_ascii_lowercase().contains(&query);
            let recent: Vec<_> = self
                .recent_repositories()
                .into_iter()
                .filter(|repo| matches(repo))
                .filter(|repo| {
                    !projects
                        .iter()
                        .flat_map(|(_, members)| members)
                        .any(|(space, _, _)| {
                            let project = ProjectRef {
                                path: space.path.clone(),
                                device: space.device_id.clone(),
                            };
                            Some(space.device_id.as_str())
                                == self.target_device.as_deref().or(local.as_deref())
                                && self
                                    .project_repositories
                                    .get(&project)
                                    .is_some_and(|known| known.eq_ignore_ascii_case(repo))
                        })
                })
                .collect();
            // The project picker's rows: one 32pt line each, artwork and
            // name. Only checkouts that share a name say where they live.
            let projects_empty = projects.is_empty();
            let recent_empty = recent.is_empty();
            let mut options: Vec<AnyElement> = Vec::new();
            if !projects.is_empty() {
                options.push(
                    popover::menu_heading(theme, "Projects")
                        .pt(px(4.0))
                        .h(px(PICKER_HEADING))
                        .into_any_element(),
                );
                for (name, members) in projects {
                    let multiple = members.len() > 1;
                    for (space, device, online) in members {
                        let project = ProjectRef {
                            path: space.path.clone(),
                            device: space.device_id.clone(),
                        };
                        let known_repository = self.project_repositories.get(&project).cloned();
                        if !matches(&name)
                            && !known_repository
                                .as_deref()
                                .is_some_and(|repo| matches(repo))
                        {
                            continue;
                        }
                        let selected = self.project_is_selected(&project, local.as_deref());
                        let loading = self.resolving_project.as_ref() == Some(&project);
                        let detail: Option<SharedString> = if loading {
                            Some("Finding repository…".into())
                        } else if multiple {
                            Some(device.clone().into())
                        } else {
                            None
                        };
                        // The repository owner's avatar, as the sidebar shows
                        // it; the project's own icon when no owner is known.
                        let avatar = owner_avatar_url(known_repository.as_deref()).or_else(|| {
                            crate::shell::project_icon::github_avatar_url(
                                self.state.read(cx),
                                &space,
                            )
                        });
                        let artwork = match avatar {
                            Some(url) => avatar_tile(url, &name, theme),
                            None => self.project_icons.render(
                                &self.state,
                                Some(&space),
                                profile.clone(),
                                selected,
                                cx,
                            ),
                        };
                        let id = format!("pr-project-{}", space.id);
                        let selector = id.clone();
                        let row = popover::picker_row(theme, selected, false, id.clone())
                            .h(px(PICKER_COMPACT_ROW))
                            .min_h(px(PICKER_COMPACT_ROW))
                            .flex_none()
                            .text_size(crate::typography::text_xs())
                            .id(SharedString::from(id))
                            .debug_selector(move || selector.clone())
                            .role(gpui::Role::Button)
                            .aria_selected(selected)
                            .tab_index(0)
                            .aria_label(format!(
                                "Open {name} repository on {device}: {}{}",
                                space.path,
                                if online { "" } else { ", offline" }
                            ))
                            .tooltip(widgets::text_tooltip(format!(
                                "{name}\n{device}\n{}",
                                space.path
                            )))
                            .child(popover::picker_icon_slot(artwork))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex_none()
                                            .max_w_full()
                                            .truncate()
                                            .child(name.clone()),
                                    )
                                    .when_some(detail, |el, detail| {
                                        el.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(crate::typography::text_xs())
                                                .text_color(theme.text_muted)
                                                .child(detail),
                                        )
                                    }),
                            )
                            .when(loading, |el| {
                                el.child(crate::loaders::mini_glyph_spinner(
                                    "pr-project-resolving",
                                    1.5,
                                    theme.loader_glyph(),
                                    cx.entity_id(),
                                    cx,
                                ))
                            })
                            // Disconnected glyph, as the device picker shows it.
                            .when(!loading && !online, |el| {
                                el.child(
                                    icon(icons::WIFI_OFF)
                                        .size(px(12.0))
                                        .flex_none()
                                        .text_color(theme.warning.opacity(0.8)),
                                )
                            })
                            .on_click(cx.listener(move |page, _, _, cx| {
                                cx.stop_propagation();
                                page.select_project(
                                    project.path.clone(),
                                    project.device.clone(),
                                    cx,
                                );
                            }));
                        options.push(row.into_any_element());
                    }
                }
            }
            if !recent.is_empty() {
                options.push(
                    popover::menu_heading(theme, "Recent repositories")
                        .pt(px(4.0))
                        .h(px(PICKER_HEADING))
                        .when(!options.is_empty(), |el| el.mt(px(4.0)))
                        .into_any_element(),
                );
                for repo in recent {
                    let selected = self
                        .repository
                        .as_ref()
                        .is_some_and(|current| current.eq_ignore_ascii_case(&repo));
                    options.push(
                        popover::picker_row(theme, selected, false, format!("pr-recent-{repo}"))
                            .h(px(PICKER_COMPACT_ROW))
                            .min_h(px(PICKER_COMPACT_ROW))
                            .flex_none()
                            .text_size(crate::typography::text_xs())
                            .id(SharedString::from(format!("pr-recent-{repo}")))
                            .debug_selector(|| "pr-recent-option".into())
                            .role(gpui::Role::Button)
                            .aria_selected(selected)
                            .tab_index(0)
                            .aria_label(format!("Open {repo}"))
                            .child(popover::picker_icon_slot(
                                match owner_avatar_url(Some(&repo)) {
                                    Some(url) => avatar_tile(url, &repo, theme),
                                    None => icon(icons::FOLDER)
                                        .size(px(14.0))
                                        .text_color(theme.text_muted)
                                        .into_any_element(),
                                },
                            ))
                            .child(div().flex_1().min_w_0().truncate().child(repo.clone()))
                            .on_click(cx.listener(move |page, _, _, cx| {
                                cx.stop_propagation();
                                page.return_focus = Some(page.repository_focus.clone());
                                page.repository_input
                                    .update(cx, |input, cx| input.set_text(&repo, cx));
                                page.select_repository(cx);
                            }))
                            .into_any_element(),
                    );
                }
            }
            // Sized outright: inside the anchored layer the card's height
            // otherwise resolves against a zero-size anchor and the list
            // collapses to a sliver under the search row.
            let headings = usize::from(!projects_empty) + usize::from(!recent_empty);
            let rows = options.len().saturating_sub(headings);
            let content = headings as f32 * PICKER_HEADING
                + if !projects_empty && !recent_empty {
                    4.0
                } else {
                    0.0
                }
                + rows as f32 * PICKER_COMPACT_ROW
                + options.len().saturating_sub(1) as f32 * popover::MENU_GAP;
            let list_height =
                content.min((f32::from(window.viewport_size().height) - 240.0).clamp(96.0, 360.0));
            // Ring, insets, the search row (its -inset top and 2px bottom
            // margins), then the gap and the list.
            let card_height = 2.0
                + 2.0 * popover::CARD_INSET
                + (34.0 - popover::CARD_INSET + 2.0)
                + if options.is_empty() {
                    0.0
                } else {
                    popover::MENU_GAP + list_height
                };
            let scrollbar = widgets::rail(
                &mut self.repository_scroll,
                "pr-repository-scrollbar",
                theme,
                cx,
                |page| &mut page.repository_scroll,
            );
            let menu = popover::popover_card(theme)
                .id("pr-repository-card")
                .debug_selector(|| "pr-repository-card".into())
                .w(px((f32::from(window.viewport_size().width) - 16.0)
                    .min(260.0)
                    .max(200.0)))
                .flex()
                .flex_col()
                .h(px(card_height))
                .on_mouse_down_out(cx.listener(|page, _, _, cx| page.close_repository_menu(cx)))
                .child(
                    popover::search_row(theme)
                        .mb(px(2.0))
                        .h(px(34.0))
                        .text_size(crate::typography::text_xs())
                        // The trailing button sits one card inset from the
                        // edge, like the row's own text.
                        .pr(px(popover::CARD_INSET + 2.0))
                        // Enter is unbound in a "PaletteSearch" input and
                        // bubbles here: it opens the typed repository, like
                        // the Open button.
                        .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                            if event.keystroke.key == "enter"
                                && !event.keystroke.modifiers.modified()
                            {
                                cx.stop_propagation();
                                page.return_focus = Some(page.repository_focus.clone());
                                page.select_repository(cx);
                            }
                        }))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(self.repository_input.clone()),
                        )
                        .child(
                            crate::surface_chrome::tab("pr-repository-load", false, theme)
                                .debug_selector(|| "pr-repository-load".into())
                                .h(px(22.0))
                                .px(px(8.0))
                                .flex_none()
                                .text_size(crate::typography::text_xs())
                                .aria_label(tr(cx, msg::native::open_repository))
                                .child(tr(cx, msg::common::open))
                                .on_click(cx.listener(|page, _, _, cx| {
                                    cx.stop_propagation();
                                    page.return_focus = Some(page.repository_focus.clone());
                                    page.select_repository(cx);
                                })),
                        ),
                )
                .when(!options.is_empty(), |el| {
                    el.child(
                        popover::menu_scroll_host("pr-repository-list-host")
                            // A scroller's minimum height is zero: without
                            // this the card's fit-content sizing squeezes the
                            // list to a sliver under the search row.
                            .flex_none()
                            .on_hover(cx.listener(|page, hovered: &bool, _, cx| {
                                if page.repository_scroll.set_list_hovered(*hovered) {
                                    cx.notify();
                                }
                            }))
                            .child(popover::faded_menu_list(
                                &self.repository_scroll.scroll,
                                popover::menu_scroll_list(
                                    "pr-repository-options",
                                    &self.repository_scroll.scroll,
                                )
                                .debug_selector(|| "pr-repository-options".into())
                                .min_w_0()
                                .h(px(list_height))
                                .flex()
                                .flex_col()
                                .gap(px(popover::MENU_GAP))
                                .children(options),
                            ))
                            .children(scrollbar),
                    )
                });
            trigger = trigger.child(popover::anchored_menu_below_end(
                "pr-repository-menu",
                menu.into_any_element(),
                self.repository_menu.closing_since(),
            ));
        }
        trigger.into_any_element()
    }

    fn close_sort_menu(&mut self, cx: &mut Context<Self>) {
        if self.sort_menu.begin_close() {
            popover::reap_popup(cx, |page: &mut Self| &mut page.sort_menu);
            cx.notify();
        }
    }

    fn render_sort_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let options = [
            (
                PullRequestSortField::Updated,
                SortDirection::Descending,
                "Recently updated",
                "pull-requests-sort-updated",
                icons::CLOCK_CIRCLE,
            ),
            (
                PullRequestSortField::Updated,
                SortDirection::Ascending,
                "Least recently updated",
                "pr-sort-updated-asc",
                icons::HISTORY,
            ),
            (
                PullRequestSortField::Opened,
                SortDirection::Descending,
                "Newest first",
                "pull-requests-sort-opened",
                icons::CALENDAR,
            ),
            (
                PullRequestSortField::Opened,
                SortDirection::Ascending,
                "Oldest first",
                "pr-sort-opened-asc",
                icons::ARCHIVE_MINIMALISTIC,
            ),
            (
                PullRequestSortField::Changes,
                SortDirection::Descending,
                "Largest changes",
                "pull-requests-sort-changes",
                icons::EXPAND_ARROWS,
            ),
            (
                PullRequestSortField::Changes,
                SortDirection::Ascending,
                "Smallest changes",
                "pr-sort-changes-asc",
                icons::COLLAPSE_ARROWS,
            ),
        ];
        let label = options
            .iter()
            .find(|(field, direction, _, _, _)| {
                *field == self.sort.field && *direction == self.sort.direction
            })
            .unwrap()
            .2;
        let mut trigger = crate::surface_chrome::tab(
            "pr-sort",
            self.sort_menu.is_open() || self.personal_view != PersonalView::Everything,
            theme,
        )
        .debug_selector(|| "pr-sort".into())
        .size(px(HEADER_CONTROL_HEIGHT))
        .rounded(px(7.0))
        .justify_center()
        .aria_label(format!("Pull request options, sorted by {label}"))
        .aria_expanded(self.sort_menu.is_open())
        .track_focus(&self.sort_focus)
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|page, _, _, _| page.sort_menu.note_trigger_press()),
        )
        .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" && page.sort_menu.is_open() {
                page.return_focus = Some(page.sort_focus.clone());
                page.close_sort_menu(cx);
            }
        }))
        .on_click(cx.listener(|page, event, window, cx| {
            cx.stop_propagation();
            let keyboard = matches!(event, gpui::ClickEvent::Keyboard(_));
            let open = if keyboard {
                page.sort_menu.is_open()
            } else {
                page.sort_menu.take_press_was_open()
            };
            if open {
                page.close_sort_menu(cx);
            } else {
                page.sort_menu.open(());
                if keyboard {
                    window.focus(&page.option_focus, cx);
                }
            }
            cx.notify();
        }))
        .child(icon(icons::LIST).size(px(14.0)).text_color(
            if self.personal_view == PersonalView::Everything {
                theme.text_muted
            } else {
                theme.text_strong
            },
        ))
        .tooltip(widgets::text_tooltip("Pull request options"));
        if self.sort_menu.get().is_some() {
            // Compact rows: a leading icon, the label, and a check on the
            // current choice.
            let row = |id: &'static str, glyph: &'static str, label: &'static str, active: bool| {
                popover::menu_row(theme, active, id)
                    .id(id)
                    .debug_selector(move || id.into())
                    .role(gpui::Role::Button)
                    .tab_index(0)
                    .aria_selected(active)
                    .aria_label(label)
                    .py(px(5.0))
                    .gap(px(8.0))
                    .text_size(crate::typography::text_xs())
                    .child(
                        icon(glyph)
                            .size(px(14.0))
                            .flex_none()
                            .text_color(if active { theme.text } else { theme.text_muted }),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .when(active, |row| {
                        row.child(
                            icon(icons::CHECK)
                                .size(px(12.0))
                                .flex_none()
                                .text_color(theme.text_muted),
                        )
                    })
            };
            let menu = popover::popover_card(theme)
                .w(px(196.0))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .on_mouse_down_out(cx.listener(|page, _, _, cx| page.close_sort_menu(cx)))
                .child(popover::menu_heading(theme, "Show").pt(px(4.0)).pb(px(2.0)))
                .children(
                    [
                        (
                            PersonalView::Everything,
                            "All pull requests",
                            "pr-view-everything",
                            icons::LIST,
                        ),
                        (
                            PersonalView::NeedsYou,
                            "Needs you",
                            "pr-view-needs-you",
                            icons::BELL,
                        ),
                        (
                            PersonalView::Starred,
                            "Starred",
                            "pr-view-starred",
                            icons::STAR,
                        ),
                    ]
                    .into_iter()
                    .map(|(view, label, id, glyph)| {
                        row(id, glyph, label, self.personal_view == view).on_click(cx.listener(
                            move |page, _, _, cx| {
                                cx.stop_propagation();
                                page.personal_view = view;
                                page.scroll_to_top();
                                page.return_focus = Some(page.sort_focus.clone());
                                page.close_sort_menu(cx);
                                cx.notify();
                            },
                        ))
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
                    popover::menu_heading(theme, "Sort by")
                        .pt(px(2.0))
                        .pb(px(2.0)),
                )
                .children(
                    options
                        .into_iter()
                        .map(|(field, direction, label, id, glyph)| {
                            let active =
                                self.sort.field == field && self.sort.direction == direction;
                            row(id, glyph, label, active)
                                .when(active, |row| row.track_focus(&self.option_focus))
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    cx.stop_propagation();
                                    page.sort = PullRequestSort { field, direction };
                                    page.return_focus = Some(page.sort_focus.clone());
                                    page.view_items = None;
                                    page.scroll_to_top();
                                    page.close_sort_menu(cx);
                                    cx.notify();
                                }))
                        }),
                );
            trigger = trigger.child(popover::anchored_menu_below_end(
                "pr-sort-menu",
                menu.into_any_element(),
                self.sort_menu.closing_since(),
            ));
        }
        trigger.into_any_element()
    }

    fn load(&mut self, refresh: bool, cx: &mut Context<Self>) {
        // An ordinary load shows the engine's stored copy at once; Refresh
        // always reaches GitHub.
        self.load_with(refresh, !refresh, cx);
    }

    /// `cached` accepts the engine's on-disk first page, whatever its age. A
    /// stored page older than [`STORED_PAGE_FRESH`] is shown and then
    /// replaced by a GitHub read in the background.
    fn load_with(&mut self, refresh: bool, cached: bool, cx: &mut Context<Self>) {
        if self.repository.is_none() || matches!(self.load_state, PullRequestsLoadState::Loading) {
            return;
        }
        self.reconcile_target_device(cx);
        // A repository's pull requests come from GitHub: an offline device
        // is read around through this computer's engine when there is one.
        let Some(route) = self
            .state
            .read(cx)
            .pull_request_route(self.target_device.as_deref(), cx)
        else {
            self.load_state = PullRequestsLoadState::Failed(PullRequestsPageError::Network);
            cx.notify();
            return;
        };
        let engine = route.engine.clone();

        // Recovery advice names the device actually asked.
        let target_name = selected_device_name(&self.state.read(cx), route.target.as_deref());
        if let Some(target) = route.target.as_deref()
            && !self.state.read(cx).device_online(target, Utc::now())
        {
            self.load_state =
                PullRequestsLoadState::Failed(PullRequestsPageError::RemoteOffline(target_name));
            cx.notify();
            return;
        }

        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let mut params = params_for_target(route.target.as_deref());
        params["repository"] = self.repository.clone().unwrap().into();
        params["refresh"] = refresh.into();
        params["cached"] = cached.into();
        params["filter"] = serde_json::to_value(self.filter).unwrap();
        self.refreshed = refresh;
        self.load_state = PullRequestsLoadState::Loading;
        // A reload starts over from the first page.
        self.more_task = None;
        self.more_error = None;
        self.request_task = Some(cx.spawn(async move |this, cx| {
            let mut result =
                fetch_page(&engine, params.clone(), cx.background_executor().clone()).await;
            if result.as_ref().is_ok_and(|page| page.items.is_empty()) && !refresh {
                let fallback = this
                    .update(cx, |page, cx| {
                        if page.generation != generation
                            || !page.automatic_filter
                            || page.filter != ChangeRequestFilter::Authored
                        {
                            return false;
                        }
                        page.set_filter(ChangeRequestFilter::All, cx);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if fallback {
                    params["filter"] = serde_json::to_value(ChangeRequestFilter::All).unwrap();
                    result = fetch_page(&engine, params, cx.background_executor().clone()).await;
                }
            }
            this.update(cx, |page, cx| {
                if page.generation != generation {
                    return;
                }

                page.request_task = None;
                // How old the page is: a stored copy keeps its fetch time.
                let age = result
                    .as_ref()
                    .ok()
                    .and_then(|page| page.fetched_at)
                    .and_then(|at| (Utc::now() - at).to_std().ok())
                    .unwrap_or_default();
                let loaded = result.map_err(|error| map_rpc_error(&error, &target_name));
                let paging = loaded.as_ref().ok().map(|page| Paging {
                    next_cursor: page.next_cursor.clone(),
                    total: page.total_count,
                });
                let succeeded = loaded.is_ok();
                page.load_state = settle_snapshot(&mut page.items, loaded.map(|page| page.items));
                page.view_items = None;
                if let Some(paging) = paging {
                    page.paging = paging;
                    page.paging_route = Some(route);
                }
                if succeeded {
                    if let Some(first) = page.items.first()
                        && valid_repository_filter(&first.repository)
                        && page
                            .items
                            .iter()
                            .all(|item| item.repository == first.repository)
                        && page.repository.as_deref() != Some(first.repository.as_str())
                    {
                        let canonical = first.repository.clone();
                        page.repository = Some(canonical.clone());
                        page.repository_input
                            .update(cx, |input, cx| input.set_text(&canonical, cx));
                        let device = page.target_device.clone();
                        crate::settings::update(
                            crate::settings::SavePolicy::Debounced,
                            cx,
                            |settings| {
                                settings.last_pull_request_repository = Some(canonical);
                                settings.last_pull_request_device = device;
                            },
                        );
                    }
                    page.automatic_filter = false;
                    page.remember_filter(page.filter);
                    let now = Instant::now();
                    let loaded_at = now.checked_sub(age).unwrap_or(now);
                    page.last_loaded_at = Some(loaded_at);
                    page.store_snapshot(loaded_at);
                    if cached && age > STORED_PAGE_FRESH {
                        page.load_with(false, false, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn store_snapshot(&mut self, at: Instant) {
        let Some(repository) = self.repository.clone() else {
            return;
        };
        let key = (self.target_device.clone(), repository, self.filter);
        self.snapshots.retain(|((target, repo, filter), ..)| {
            !(target == &key.0 && repo.eq_ignore_ascii_case(&key.1) && filter == &key.2)
        });
        self.snapshots
            .push((key, self.items.clone(), at, self.paging.clone()));
        if self.snapshots.len() > 12 {
            self.snapshots.remove(0);
        }
    }

    /// Append the next page. Items already on the board keep their place;
    /// a PR that moved between pages since the first load is not repeated.
    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(cursor) = self.paging.next_cursor.clone() else {
            return;
        };
        if self.more_task.is_some()
            || self.repository.is_none()
            || matches!(self.load_state, PullRequestsLoadState::Loading)
        {
            return;
        }
        let Some(route) = self
            .state
            .read(cx)
            .pull_request_route(self.target_device.as_deref(), cx)
        else {
            self.more_error = Some(PullRequestsPageError::Network);
            toast_page_error(&PullRequestsPageError::Network, None, cx);
            cx.notify();
            return;
        };
        // The route moved since the cursor was issued: its next page could
        // belong to another viewer, so start the listing over instead.
        if !self
            .paging_route
            .as_ref()
            .is_some_and(|issued| issued.same(&route))
        {
            self.load(false, cx);
            return;
        }
        let engine = route.engine;
        let target_name = selected_device_name(&self.state.read(cx), route.target.as_deref());
        let generation = self.generation;
        let mut params = params_for_target(route.target.as_deref());
        params["repository"] = self.repository.clone().unwrap().into();
        params["filter"] = serde_json::to_value(self.filter).unwrap();
        params["after"] = cursor.into();
        // Pages after a refreshed first page must be as fresh as it is.
        params["refresh"] = self.refreshed.into();
        self.more_error = None;
        self.more_task = Some(cx.spawn(async move |this, cx| {
            let result = fetch_page(&engine, params, cx.background_executor().clone()).await;
            this.update(cx, |page, cx| {
                if page.generation != generation {
                    return;
                }
                page.more_task = None;
                match result {
                    Ok(next) => {
                        let known: HashSet<String> =
                            page.items.iter().map(|item| item.url.clone()).collect();
                        page.items.extend(
                            next.items
                                .into_iter()
                                .filter(|item| !known.contains(&item.url)),
                        );
                        page.paging = Paging {
                            next_cursor: next.next_cursor,
                            total: next.total_count.or(page.paging.total),
                        };
                        page.view_items = None;
                        page.store_snapshot(page.last_loaded_at.unwrap_or_else(Instant::now));
                    }
                    Err(error) => {
                        let error = map_rpc_error(&error, &target_name);
                        toast_page_error(&error, None, cx);
                        page.more_error = Some(error);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// "Load more" beneath the last group, with the remaining count when
    /// GitHub reports it. Pages load only on request, sparing the user's
    /// GitHub rate limit.
    fn render_load_more(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.paging.next_cursor.as_ref()?;
        let loading = self.more_task.is_some();
        let remaining = self
            .paging
            .total
            .map(|total| total.saturating_sub(self.items.len() as u64))
            .filter(|remaining| *remaining > 0);
        let label = match (loading, &self.more_error, remaining) {
            (true, ..) => "Loading more…".to_owned(),
            (false, Some(_), _) => "Try again".to_owned(),
            (false, None, Some(remaining)) => format!("Load {} more", remaining.min(50)),
            (false, None, None) => "Load more".to_owned(),
        };
        Some(
            div()
                .mt(px(Theme::SPACE_LG))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(Theme::SPACE_SM))
                .child(
                    // A filled, borderless button: the list's own material.
                    widgets::action_button(theme, widgets::ActionTone::Filled)
                        .id("pull-requests-load-more")
                        .debug_selector(|| "pull-requests-load-more".to_string())
                        .role(gpui::Role::Button)
                        .aria_label(label.clone())
                        .tab_index(0)
                        .h(px(HEADER_CONTROL_HEIGHT))
                        .px(px(14.0))
                        .gap(px(8.0))
                        .when(loading, |el| {
                            el.opacity(0.7).child(crate::loaders::mini_glyph_spinner(
                                "pull-requests-more-spinner",
                                1.5,
                                theme.loader_glyph(),
                                cx.entity_id(),
                                cx,
                            ))
                        })
                        .child(label)
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.more_error = None;
                            page.load_more(cx)
                        })),
                )
                .into_any_element(),
        )
    }

    fn render_device_switcher(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (devices, local_id) = {
            let state = self.state.read(cx);
            (
                eligible_desktop_devices(&state.devices),
                state.local_device_id.clone(),
            )
        };
        if devices.len() <= 1 {
            return div().into_any_element();
        }

        let effective = self.target_device.clone().or_else(|| local_id.clone());
        let selected = devices
            .iter()
            .find(|device| Some(device.id.as_str()) == effective.as_deref());
        let label: SharedString = selected
            .map(|device| device.name.clone().into())
            .unwrap_or_else(|| SharedString::from("This device"));
        let glyph = selected
            .map(|device| platform_icon(&device.platform))
            .unwrap_or(icons::LAPTOP);
        let open = self.device_menu.is_open();

        let mut trigger = div()
            .id("pull-requests-device-switcher")
            .role(gpui::Role::Button)
            .aria_label(format!("Desktop device: {label}"))
            .aria_expanded(open)
            .track_focus(&self.device_focus)
            .tab_index(0)
            .border_1()
            .border_color(gpui::transparent_black())
            .flex_none()
            .h(px(HEADER_CONTROL_HEIGHT))
            .px(px(10.0))
            .rounded(px(7.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .text_size(crate::typography::text_xs())
            .font_weight(gpui::FontWeight::MEDIUM)
            .bg(if open {
                theme.glass_hover()
            } else {
                catalog_ui::control_fill(theme)
            })
            .when(!open, |element| {
                let hover = theme.glass_hover();
                element.hover(move |style| style.bg(hover))
            })
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|page, _, _, _| page.device_menu.note_trigger_press()),
            )
            .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && page.device_menu.is_open() {
                    cx.stop_propagation();
                    page.return_focus = Some(page.device_focus.clone());
                    page.close_device_menu(cx);
                }
            }))
            .on_click(cx.listener(|page, event, window, cx| {
                let keyboard = matches!(event, gpui::ClickEvent::Keyboard(_));
                let was_open = if keyboard {
                    page.device_menu.is_open()
                } else {
                    page.device_menu.take_press_was_open()
                };
                if was_open {
                    page.close_device_menu(cx);
                } else {
                    page.device_menu.open(());
                    if keyboard {
                        window.focus(&page.option_focus, cx);
                    }
                }
                cx.notify();
            }))
            .child(icon(glyph).size(px(16.0)).text_color(theme.text_muted))
            .child(
                div()
                    .max_w(px(130.0))
                    .truncate()
                    .text_size(crate::typography::text_sm())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child(label),
            )
            .child(
                icon(icons::ALT_ARROW_DOWN)
                    .size(px(14.0))
                    .text_color(theme.text_muted.opacity(0.5)),
            );

        if self.device_menu.get().is_some() {
            let closing = self.device_menu.closing_since();
            let menu = popover::popover_card(theme)
                .w(px(240.0))
                .on_mouse_down_out(cx.listener(|page, _, _, cx| page.close_device_menu(cx)))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(repository_menu_label(theme, "Desktop devices"))
                .children(devices.into_iter().enumerate().map(|(index, device)| {
                    let active = effective.as_deref() == Some(device.id.as_str());
                    let local = local_id.as_deref() == Some(device.id.as_str());
                    let device_id = device.id.clone();
                    let name: SharedString = device.name.clone().into();
                    let online = self.state.read(cx).device_online(&device.id, Utc::now());
                    popover::menu_row(theme, active, format!("pull-requests-device-row-{index}"))
                        .id(("pull-requests-device-row", index))
                        .when(active, |row| row.track_focus(&self.option_focus))
                        .role(gpui::Role::Button)
                        .aria_label(format!(
                            "{}{}",
                            device.name,
                            if online { "" } else { ", offline" }
                        ))
                        .aria_selected(active)
                        .tab_index(0)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.return_focus = Some(page.device_focus.clone());
                            page.set_target_device((!local).then(|| device_id.clone()), cx);
                        }))
                        .child(
                            icon(platform_icon(&device.platform))
                                .size(px(16.0))
                                .text_color(theme.text_muted),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .when(local, |element| {
                            element.child(
                                div()
                                    .text_size(crate::typography::text_xs())
                                    .text_color(theme.text_muted)
                                    .child(tr(cx, msg::native::this_device)),
                            )
                        })
                        .when(!online, |element| {
                            element.child(
                                div()
                                    .text_size(crate::typography::text_xs())
                                    .text_color(theme.text_muted)
                                    .child(tr(cx, msg::projects::masters_offline)),
                            )
                        })
                        .child(div().size(px(6.0)).rounded_full().bg(if online {
                            theme.success
                        } else {
                            crate::theme::ink(0.2)
                        }))
                }));
            trigger = trigger.child(popover::anchored_menu(
                "pull-requests-device-menu",
                menu.into_any_element(),
                closing,
            ));
        }

        trigger.into_any_element()
    }

    fn render_empty_or_error(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let glyph = match &self.load_state {
            PullRequestsLoadState::Failed(PullRequestsPageError::Authentication) => {
                icons::KEY_MINIMALISTIC
            }
            PullRequestsLoadState::Failed(PullRequestsPageError::RemoteOffline(_)) => {
                icons::WIFI_OFF
            }
            PullRequestsLoadState::Failed(_) => icons::INFO_CIRCLE,
            _ => icons::PULL_REQUEST,
        };
        let (title, body) = match &self.load_state {
            PullRequestsLoadState::Failed(error) => error_copy(error),
            _ if self.repository.is_none() => (
                "Choose a repository".into(),
                "No GitHub repository was found for this project. Choose one to load your open pull requests.".into(),
            ),
            PullRequestsLoadState::Idle => (
                "Ready when you are".into(),
                "Refresh to load this repository on the selected device.".into(),
            ),
            _ => match self.filter {
                ChangeRequestFilter::Authored => (
                    "No pull requests authored by you".into(),
                    "Your open pull requests in this repository will appear here.".into(),
                ),
                ChangeRequestFilter::Reviewing => (
                    "No reviews requested".into(),
                    "Pull requests waiting for your review will appear here.".into(),
                ),
                ChangeRequestFilter::All => (
                    "No open pull requests".into(),
                    "This repository has no open pull requests. New ones will appear here.".into(),
                ),
                ChangeRequestFilter::Merged => (
                    "No merged pull requests".into(),
                    "Merged pull requests in this repository will appear here.".into(),
                ),
                ChangeRequestFilter::AllStates => (
                    "No pull requests".into(),
                    "Pull requests in this repository will appear here.".into(),
                ),
            },
        };
        div()
            .mt(px(72.0))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .text_center()
            .child(
                div()
                    .mb(px(Theme::SPACE_LG))
                    .child(icon(glyph).size(px(24.0)).text_color(theme.text_muted)),
            )
            .child(
                div()
                    .w(px(420.0))
                    .max_w_full()
                    .text_size(crate::typography::text_lg())
                    .line_height(crate::typography::ui_rems(22.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child(SharedString::from(title)),
            )
            .child(
                div()
                    .mt(px(6.0))
                    // A definite width: wrapped text measured against an
                    // unresolved one lays out a line short, and the second
                    // line paints over the gap to the action below.
                    .w(px(420.0))
                    .max_w_full()
                    .debug_selector(|| "pr-empty-description".into())
                    .text_size(crate::typography::text_sm())
                    .line_height(crate::typography::ui_rems(20.0))
                    .text_color(theme.text_muted)
                    .child(SensitiveText::new(body)),
            )
            .when(
                self.repository.is_none()
                    && !matches!(self.load_state, PullRequestsLoadState::Failed(_)),
                |el| {
                    el.child(
                        empty_action("pr-empty-choose-repository", "Choose repository", theme)
                            .on_click(cx.listener(|page, _, window, cx| {
                                page.repository_menu.open(());
                                window.focus(&page.repository_input.read(cx).focus_handle(cx), cx);
                                cx.notify();
                            })),
                    )
                },
            )
            .when(
                matches!(self.load_state, PullRequestsLoadState::Ready)
                    && self.filter != ChangeRequestFilter::AllStates,
                |el| {
                    el.child(
                        empty_action("pr-empty-show-all", "Show all pull requests", theme)
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.select_filter(ChangeRequestFilter::AllStates, cx)
                            })),
                    )
                },
            )
            .when(
                self.repository.is_some() && matches!(self.load_state, PullRequestsLoadState::Idle),
                |el| {
                    el.child(
                        empty_action("pr-empty-load", "Load pull requests", theme)
                            .on_click(cx.listener(|page, _, _, cx| page.refresh(cx))),
                    )
                },
            )
            .when(
                matches!(
                    self.load_state,
                    PullRequestsLoadState::Failed(ref error)
                        if *error != PullRequestsPageError::RateLimited
                ),
                |el| {
                    el.child(
                        empty_action("pull-requests-retry", "Try again", theme)
                            .on_click(cx.listener(|page, _, _, cx| page.refresh(cx))),
                    )
                },
            )
            .into_any_element()
    }
}

fn empty_action(id: &'static str, label: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    widgets::ghost_action(theme)
        .id(id)
        .debug_selector(move || id.into())
        .role(gpui::Role::Button)
        .tab_index(0)
        .mt(px(20.0))
        .flex_none()
        .min_h(px(32.0))
        .line_height(crate::typography::ui_rems(18.0))
        .px(px(14.0))
        .border_1()
        .border_color(theme.border)
        .child(label)
}

/// The results list's rail geometry, read from the list state itself (the
/// file tree's approach): viewport, content extent, and the offset as a
/// positive distance from the top.
fn board_rail_geometry(list: &ListState) -> Option<(popover::MenuScrollbarMetrics, gpui::Pixels)> {
    let bounds = list.viewport_bounds();
    let viewport = f32::from(bounds.size.height);
    let max_scroll = f32::from(list.max_offset_for_scrollbar().y);
    let offset = -f32::from(list.scroll_px_offset_for_scrollbar().y);
    let metrics =
        popover::MenuScrollbarMetrics::from_parts(viewport, viewport + max_scroll, offset)?;
    Some((metrics, bounds.top()))
}

fn board_scroll_overflow(list: &ListState) -> (bool, bool) {
    let offset = -f32::from(list.scroll_px_offset_for_scrollbar().y);
    let max = f32::from(list.max_offset_for_scrollbar().y);
    (offset > 0.5, offset < max - 0.5)
}

impl PullRequestsPage {
    fn apply_board_rail_target(
        &mut self,
        metrics: &popover::MenuScrollbarMetrics,
        track_top: gpui::Pixels,
        pointer_y: gpui::Pixels,
    ) -> bool {
        let Some(fraction) =
            popover::ScrollRailHost::rail_bar(self).drag_target_in(metrics, track_top, pointer_y)
        else {
            return false;
        };
        self.board_list.set_offset_from_scrollbar(gpui::Point::new(
            px(0.0),
            px(-fraction * metrics.max_scroll),
        ));
        true
    }
}

/// The results scroll through the virtualized list; empty, error and
/// skeleton states scroll through the page's handle.
impl popover::ScrollRailHost for PullRequestsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }
    fn rail_scroll(&self) -> Option<ScrollHandle> {
        self.scroll.rail_scroll()
    }
    fn rail_metrics(&mut self) -> Option<popover::MenuScrollbarMetrics> {
        if !self.board_list_active {
            let scroll = self.scroll.rail_scroll()?;
            self.rail_bar().note_scroll(&scroll);
            return self.rail_bar().metrics(&scroll);
        }
        let (metrics, _) = board_rail_geometry(&self.board_list)?;
        let offset = -f32::from(self.board_list.scroll_px_offset_for_scrollbar().y);
        self.rail_bar().note_scroll_offset(offset);
        Some(metrics)
    }
    fn rail_press(&mut self, pointer_y: gpui::Pixels) -> bool {
        if !self.board_list_active {
            let Some(scroll) = self.scroll.rail_scroll() else {
                return false;
            };
            return self.rail_bar().begin_press(&scroll, pointer_y);
        }
        let Some((metrics, track_top)) = board_rail_geometry(&self.board_list) else {
            return false;
        };
        self.rail_bar()
            .begin_press_in(&metrics, track_top, pointer_y);
        self.apply_board_rail_target(&metrics, track_top, pointer_y)
    }
    fn rail_drag_to(&mut self, pointer_y: gpui::Pixels) -> bool {
        if !self.board_list_active {
            let Some(scroll) = self.scroll.rail_scroll() else {
                return false;
            };
            return self.rail_bar().drag_to(&scroll, pointer_y);
        }
        let Some((metrics, track_top)) = board_rail_geometry(&self.board_list) else {
            return false;
        };
        self.apply_board_rail_target(&metrics, track_top, pointer_y)
    }
}

impl Render for PullRequestsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(focus) = self.return_focus.take() {
            window.focus(&focus, cx);
        }
        let theme = Theme::of(cx).clone();
        let initial_loading =
            self.items.is_empty() && matches!(self.load_state, PullRequestsLoadState::Loading);
        let refreshing =
            !self.items.is_empty() && matches!(self.load_state, PullRequestsLoadState::Loading);
        let refresh_error =
            !self.items.is_empty() && matches!(self.load_state, PullRequestsLoadState::Failed(_));
        // A failed refresh keeps the last results on screen and says so
        // once, as a toast.
        if refresh_error && !self.refresh_error_shown {
            if let PullRequestsLoadState::Failed(error) = &self.load_state {
                let error = error.clone();
                cx.defer(move |cx| {
                    toast_page_error(&error, Some("Showing the last loaded results."), cx)
                });
            }
        }
        self.refresh_error_shown = refresh_error;
        let count = (!initial_loading
            && !matches!(self.load_state, PullRequestsLoadState::Failed(_))
            || !self.items.is_empty())
        .then(|| {
            let landed = self.items.iter().filter(|item| self.landed(item, cx));
            self.paging
                .total
                .map_or(self.items.len(), |total| {
                    (total as usize).max(self.items.len())
                })
                .saturating_sub(landed.count())
        });
        let (state, target) = (self.state.clone(), self.target_device.clone());
        self.merge_queue
            .update(cx, |queue, cx| queue.show(&state, target, cx));
        let board = self.board(cx);
        let items = board.items.clone();
        let layout = self
            .content_width
            .map(table_layout)
            .unwrap_or(PullRequestTableLayout::Narrow);
        let scroll = self.scroll.scroll.clone();
        let width_probe = {
            let page = cx.weak_entity();
            gpui::canvas(
                move |bounds, window, cx| {
                    let width = table_content_width(f32::from(bounds.size.width));
                    // Notify after layout completes so the next frame uses the
                    // new outlet width even when resizing across a breakpoint.
                    window.defer(cx, move |_, cx| {
                        page.update(cx, |page, cx| {
                            if page
                                .content_width
                                .is_none_or(|current| (current - width).abs() > 0.5)
                            {
                                page.content_width = Some(width);
                                cx.notify();
                            }
                        })
                        .ok();
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        };

        let loading = initial_loading || refreshing;
        let freshness: SharedString = match self.last_loaded_at {
            Some(at) if at.elapsed().as_secs() < 60 => {
                "Loaded just now · Refresh pull requests".into()
            }
            Some(at) => format!(
                "Loaded {}m ago · Refresh pull requests",
                at.elapsed().as_secs() / 60
            )
            .into(),
            None => "Refresh pull requests".into(),
        };

        // The Plugins page's hierarchy: title and subtitle, a toolbar with a
        // short search and the repository beside it, then the state tabs.
        let filters = [
            (ChangeRequestFilter::All, "Open", "pr-filter-all"),
            (ChangeRequestFilter::Merged, "Merged", "pr-filter-merged"),
            (
                ChangeRequestFilter::AllStates,
                "All",
                "pr-filter-all-states",
            ),
        ];
        // A segmented control, like the detail pane's Summary / Code: a soft
        // track with the selected state raised on it.
        let tabs = div()
            .id("pr-filter-tray")
            .role(gpui::Role::TabList)
            .aria_label(tr(cx, msg::native::pull_requests_to_show))
            .flex_none()
            .p(px(2.0))
            .bg(theme.pill_bg())
            .map(|el| {
                crate::card::squircle(
                    el,
                    crate::card::PILL_SQUIRCLE,
                    theme.panel_bg(),
                    None,
                    &theme,
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .children(filters.into_iter().map(|(filter, label, id)| {
                        let selected = self.filter == filter;
                        let hover = theme.glass_hover();
                        div()
                            .id(id)
                            .debug_selector(move || id.into())
                            .role(gpui::Role::Tab)
                            .aria_selected(selected)
                            .tab_index(0)
                            .h(px(24.0))
                            .px(px(10.0))
                            .flex()
                            .items_center()
                            .text_size(crate::typography::text_xs())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if selected {
                                theme.text_strong
                            } else {
                                theme.text_muted
                            })
                            .cursor_pointer()
                            .when(selected, |el| {
                                el.bg(theme.pill_selected())
                                    .when(!theme.appearance.is_dark(), |el| {
                                        el.shadow(crate::theme::card_selected_shadows())
                                    })
                                    .map(|el| {
                                        crate::card::squircle(
                                            el,
                                            6.0,
                                            theme.pill_bg(),
                                            None,
                                            &theme,
                                        )
                                    })
                            })
                            .when(!selected, |el| {
                                el.rounded(px(6.0))
                                    .hover(move |style| style.bg(hover).text_color(theme.text))
                            })
                            .focus_visible(|style| style.border_2().border_color(theme.accent))
                            .child(label)
                            .on_click(
                                cx.listener(move |page, _, _, cx| page.select_filter(filter, cx)),
                            )
                    })),
            );
        let search = catalog_ui::search_field(
            &theme,
            Some(PR_SEARCH_WIDTH),
            self.search.clone().into_any_element(),
        )
        .flex_shrink(1.0)
        .min_w(px(120.0))
        .when(!self.query.is_empty(), |el| {
            el.child(
                div()
                    .id("pull-requests-clear-search")
                    .role(gpui::Role::Button)
                    .aria_label(tr(cx, msg::native::clear_search))
                    .tab_index(0)
                    .flex_none()
                    .size(px(18.0))
                    .mr(px(-4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(crate::theme::ink(0.06)))
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.search.update(cx, |input, cx| input.set_text("", cx));
                        page.query.clear();
                        page.view_items = None;
                        page.scroll_to_top();
                        cx.notify();
                    }))
                    .child(
                        icon(icons::CLOSE)
                            .size(px(12.0))
                            .text_color(theme.text_muted),
                    ),
            )
        });
        // Plugins' ghost refresh button; a spinner stands in while loading.
        let refresh_hover = theme.glass_hover();
        let refresh = div()
            .id("pull-requests-refresh")
            .debug_selector(|| "pull-requests-refresh".to_string())
            .role(gpui::Role::Button)
            .aria_label(tr(cx, msg::native::refresh_pull_requests))
            .aria_description(if loading {
                "Loading pull requests"
            } else {
                "Fetch the latest results from GitHub"
            })
            .tab_index(0)
            .flex_none()
            .size(px(28.0))
            .rounded(px(7.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |style| style.bg(refresh_hover))
            .when(loading, |el| el.opacity(0.5))
            .on_click(cx.listener(|page, _, _, cx| page.refresh(cx)))
            .child(if refreshing {
                crate::loaders::mini_glyph_spinner(
                    "pull-requests-refresh-spinner",
                    1.75,
                    theme.loader_glyph(),
                    cx.entity_id(),
                    cx,
                )
                .into_any_element()
            } else {
                icon(icons::REFRESH)
                    .size(px(14.0))
                    .text_color(theme.text_muted)
                    .into_any_element()
            })
            .tooltip(widgets::text_tooltip(freshness));
        // One line at every width: the search and repository give way
        // before anything wraps.
        let toolbar = div()
            .flex()
            .flex_nowrap()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .child(search)
            .child(div().flex_1().min_w_0())
            .child(refresh)
            .child(self.render_repository_menu(&theme, window, cx))
            .child(self.render_device_switcher(&theme, cx))
            .child(self.render_sort_menu(&theme, cx));
        let header = widgets::page_column()
            .id("pull-requests-column")
            .debug_selector(|| "pull-requests-column".to_owned())
            .max_w(px(PR_PAGE_MAX_WIDTH))
            .px(px(PR_PAGE_HORIZONTAL_PADDING))
            // Clear of the titlebar's controls, which sit over the page's top
            // edge while the sidebar is closed.
            .pt(px(self.header_inset))
            .pb(px(Theme::SPACE_LG))
            .flex_none()
            .text_size(crate::typography::text_xs())
            .line_height(px(16.0))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(20.0))
                            .line_height(crate::typography::ui_rems(28.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_strong)
                            .child("Pull requests"),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child("Review and manage pull requests across your repositories."),
                    ),
            )
            .child(div().mt(px(16.0)).child(toolbar))
            .child(
                div()
                    .mt(px(20.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(tabs)
                    .child(div().flex_1())
                    .when_some(count, |el, count| {
                        el.child(
                            div()
                                .id("pull-requests-count")
                                .text_color(theme.text_muted)
                                .child(if self.query.is_empty() {
                                    format!(
                                        "{count} pull request{}",
                                        if count == 1 { "" } else { "s" }
                                    )
                                } else {
                                    format!("{} of {} pull requests", items.len(), self.items.len())
                                }),
                        )
                    }),
            );
        // Results render through the virtualized list; every other state is
        // a short page in an ordinary scroll view.
        let board_list_active =
            !initial_loading && !self.items.is_empty() && !board.rows.is_empty();
        self.board_list_active = board_list_active;
        let content = if board_list_active {
            None
        } else if initial_loading {
            Some(crate::pull_request_skeleton::board(
                layout,
                cx.entity_id(),
                &theme,
                cx,
            ))
        } else if self.items.is_empty() {
            Some(self.render_empty_or_error(&theme, cx))
        } else {
            Some(
                div()
                    .id("pull-requests-no-results")
                    .debug_selector(|| "pull-requests-no-results".to_string())
                    .py(px(48.0))
                    .text_center()
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text_muted)
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(match self.personal_view {
                        PersonalView::NeedsYou => "Nothing needs your attention",
                        PersonalView::Starred => "No starred pull requests",
                        PersonalView::Everything => "No matching pull requests",
                    })
                    .child(
                        empty_action("pr-empty-clear-search", "Show all pull requests", &theme)
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.search.update(cx, |input, cx| input.set_text("", cx));
                                page.query.clear();
                                page.personal_view = PersonalView::Everything;
                                page.view_items = None;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            )
        };
        let load_more = (!board_list_active && !initial_loading && !self.items.is_empty())
            .then(|| self.render_load_more(&theme, cx))
            .flatten();
        // With nothing else to list, the queue still leads the page.
        let queue =
            (!board_list_active && !initial_loading && !board.queue.is_empty()).then(|| {
                div().pb(px(32.0)).children(
                    (0..board.rows.len()).map(|index| self.board_row(&board, index, &theme, cx)),
                )
            });
        let scrollbar = popover::rail(self, "pull-requests-scrollbar", &theme, cx);
        let results = match content {
            None => {
                let overflow = self.board_list.clone();
                crate::edge_fade::edge_faded(
                    PR_SCROLL_FADE_BAND,
                    true,
                    true,
                    div()
                        .id("pull-requests-scroll")
                        .debug_selector(|| "pull-requests-scroll".into())
                        .size_full()
                        .child(
                            list(
                                self.board_list.clone(),
                                cx.processor(Self::render_board_row),
                            )
                            .size_full(),
                        ),
                )
                .fade_overflow_y_with(move |_| board_scroll_overflow(&overflow))
                .into_any_element()
            }
            Some(content) => crate::edge_fade::edge_faded(
                PR_SCROLL_FADE_BAND,
                true,
                true,
                div()
                    .id("pull-requests-scroll")
                    .debug_selector(|| "pull-requests-scroll".into())
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .child(
                        div()
                            .w_full()
                            .max_w(px(PR_PAGE_MAX_WIDTH))
                            .mx_auto()
                            .px(px(PR_PAGE_HORIZONTAL_PADDING))
                            .pt(px(8.0))
                            .pb(px(32.0))
                            .children(queue)
                            .child(content)
                            .children(load_more),
                    ),
            )
            .fade_overflow_y(&scroll)
            .into_any_element(),
        };
        // Keep the page actions reachable while browsing a long list. Only the
        // results scroll; the shared edges remain identical in every layout.
        div()
            .id("pull-requests-page")
            .size_full()
            .flex()
            .flex_col()
            .pt(px(26.0))
            .child(header)
            .child(
                div()
                    .id("pull-requests-scroll-host")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .on_hover(cx.listener(|page, hovered: &bool, _, cx| {
                        if page.scroll.set_list_hovered(*hovered) {
                            cx.notify();
                        }
                    }))
                    .child(width_probe)
                    .child(results)
                    .children(scrollbar),
            )
    }
}

impl PullRequestsPage {
    /// One row of the virtualized board, framed in the page column. Built
    /// only while on screen.
    fn render_board_row(
        &mut self,
        index: usize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(board) = self.board.clone() else {
            return div().into_any_element();
        };
        let theme = Theme::of(cx).clone();
        let content = self.board_row(&board, index, &theme, cx);
        div()
            .w_full()
            .flex()
            .justify_center()
            .when(index == 0, |el| el.pt(px(8.0)))
            .when(index + 1 == board.rows.len(), |el| el.pb(px(32.0)))
            .child(
                div()
                    .w_full()
                    .max_w(px(PR_PAGE_MAX_WIDTH))
                    .px(px(PR_PAGE_HORIZONTAL_PADDING))
                    .child(content),
            )
            .into_any_element()
    }

    fn board_row(
        &mut self,
        board: &Board,
        index: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = board.rows.get(index).copied() else {
            return div().into_any_element();
        };
        match row {
            BoardRow::Group {
                group,
                count,
                closed,
                first,
            } => self
                .render_group_header(group, count, closed, theme, cx)
                .when(!first, |el| {
                    let previous_closed = matches!(
                        board.rows.get(index - 1),
                        Some(BoardRow::Group { closed: true, .. })
                    );
                    el.pt(px(if previous_closed { 8.0 } else { 32.0 }))
                })
                .pb(px(if closed { 0.0 } else { 8.0 }))
                .into_any_element(),
            BoardRow::Item { index, first, last } => {
                let Some(item) = board.items.get(index) else {
                    return div().into_any_element();
                };
                let layout = self
                    .content_width
                    .map(table_layout)
                    .unwrap_or(PullRequestTableLayout::Narrow);
                let removal = self
                    .merge_queue
                    .read(cx)
                    .removal(&item.url, &item.head_ref_oid);
                // Each row paints its slice of the group's card.
                div()
                    .w_full()
                    .bg(widgets::block_fill(theme))
                    .when(first, |el| el.rounded_t(px(12.0)))
                    .when(last, |el| el.rounded_b(px(12.0)))
                    .child(render_table_row(
                        item,
                        layout,
                        self.content_width
                            .is_some_and(|width| width < PR_TIGHT_ROW_WIDTH),
                        self.sort.field,
                        first,
                        last,
                        self.selected_url.as_deref() == Some(item.url.as_str()),
                        removal,
                        theme,
                        cx,
                    ))
                    .into_any_element()
            }
            BoardRow::Queued { index, first, last } => div()
                .w_full()
                .bg(widgets::block_fill(theme))
                .when(first, |el| el.rounded_t(px(12.0)))
                .when(last, |el| el.rounded_b(px(12.0)))
                .children(board.queue.get(index).map(|entry| {
                    let selected = self.selected_url.as_deref() == Some(entry.url.as_str());
                    MergeQueue::row(&self.merge_queue, entry, (first, last), selected, theme, cx)
                }))
                .into_any_element(),
            BoardRow::Footer => self
                .render_load_more(theme, cx)
                .unwrap_or_else(|| div().into_any_element()),
        }
    }

    fn render_group_header(
        &mut self,
        group: PullRequestGroup,
        count: usize,
        closed: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let reveal = crate::motion::state_t(
            &format!("pr-group-{}-{}", cx.entity_id(), group.key()),
            !closed,
            crate::motion::GLYPH_STATE,
            crate::motion::reduced_motion(cx),
        );
        let label = match &self.board {
            Some(board)
                if group == PullRequestGroup::Queue
                    && board
                        .queue
                        .first()
                        .is_some_and(|entry| entry.service == MergeService::Github) =>
            {
                "GitHub's merge queue"
            }
            _ => group.label(),
        };
        div().w_full().child(
            div()
                .id(SharedString::from(format!(
                    "pull-requests-group-{}",
                    group.key()
                )))
                .debug_selector(move || format!("pull-requests-group-{}", group.key()))
                .role(gpui::Role::Button)
                .aria_label(format!("{label}, {count} pull requests"))
                .aria_expanded(!closed)
                .tab_index(0)
                .min_h(px(24.0))
                .px_0()
                .flex()
                .items_center()
                .gap(px(Theme::SPACE_SM))
                .cursor_pointer()
                .on_click(cx.listener(move |page, _, _, cx| {
                    if !page.collapsed_groups.remove(&group) {
                        page.collapsed_groups.insert(group);
                    }
                    cx.notify();
                }))
                .child(
                    icon(icons::ALT_ARROW_RIGHT)
                        .size(px(14.0))
                        .text_color(theme.text_muted)
                        .with_transformation(gpui::Transformation::rotate(gpui::percentage(
                            reveal * 0.25,
                        ))),
                )
                .child(widgets::section_label(theme, label).px_0())
                .child(
                    div()
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(count.to_string()),
                ),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PullRequestTableLayout {
    Narrow,
    Compact,
    Wide,
}

fn table_layout(width: f32) -> PullRequestTableLayout {
    if width < 640.0 {
        PullRequestTableLayout::Narrow
    } else if width < 900.0 {
        PullRequestTableLayout::Compact
    } else {
        PullRequestTableLayout::Wide
    }
}

fn table_content_width(container_width: f32) -> f32 {
    (container_width - PR_PAGE_HORIZONTAL_PADDING * 2.0)
        .max(0.0)
        .min(PR_PAGE_MAX_WIDTH - PR_PAGE_HORIZONTAL_PADDING * 2.0)
}

fn sort_pull_requests(items: &mut [ChangeRequestListItem], sort: PullRequestSort) {
    items.sort_by(|left, right| {
        let primary = match sort.field {
            PullRequestSortField::Changes => left
                .additions
                .saturating_add(left.deletions)
                .cmp(&right.additions.saturating_add(right.deletions)),
            PullRequestSortField::Opened => left.created_at.cmp(&right.created_at),
            PullRequestSortField::Updated => left.updated_at.cmp(&right.updated_at),
        };
        let primary = match sort.direction {
            SortDirection::Ascending => primary,
            SortDirection::Descending => primary.reverse(),
        };
        primary
            .then_with(|| right.updated_at.cmp(&left.updated_at))
            .then_with(|| left.repository.cmp(&right.repository))
            .then_with(|| left.number.cmp(&right.number))
    });
}

fn pull_request_key(item: &ChangeRequestListItem) -> String {
    format!("{}#{}", item.repository, item.number)
}

pub(crate) fn table_row_shell(
    _layout: PullRequestTableLayout,
    first: bool,
    last: bool,
    theme: &Theme,
) -> gpui::Div {
    // One shape at every width: two lines beside the star, so the row stays
    // compact when the board shares the window with an open pull request.
    widgets::card_row(theme, first)
        .mx_0()
        .pl(px(16.0))
        .pr(px(10.0))
        .py(px(12.0))
        .when(first, |row| row.rounded_t(px(12.0)))
        .when(last, |row| row.rounded_b(px(12.0)))
        .flex_nowrap()
        .min_w_0()
        .min_h(px(PR_TABLE_ROW_HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(Theme::SPACE_MD))
}

fn render_table_row(
    item: &ChangeRequestListItem,
    _layout: PullRequestTableLayout,
    tight: bool,
    sort_field: PullRequestSortField,
    first: bool,
    last: bool,
    selected: bool,
    removal: Option<String>,
    theme: &Theme,
    cx: &gpui::App,
) -> AnyElement {
    let star = star_button(&item.url, theme, cx);
    let url = item.url.clone();
    let row = table_row_shell(_layout, first, last, theme)
        .id(SharedString::from(format!(
            "pull-request-row-{}",
            pull_request_key(item)
        )))
        .debug_selector(|| "pull-request-row".to_string())
        .role(gpui::Role::Link)
        .aria_label(format!(
            "{}: {} #{}. {}. Open pull request",
            item.title,
            item.repository,
            item.number,
            status_description(item)
        ))
        .tab_index(0)
        .when(selected, |el| el.bg(theme.glass_hover()))
        .cursor_pointer()
        .hover(|style| style.bg(theme.glass_hover()))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            crate::pull_request_detail::open(&url, window, cx);
        });
    let (date_label, timestamp) = if sort_field == PullRequestSortField::Opened {
        ("Opened", item.created_at)
    } else {
        ("Updated", item.updated_at)
    };
    let exact = SharedString::from(format!(
        "{date_label} {} · {}",
        relative_time(timestamp, Utc::now()),
        timestamp.format("%b %d, %Y at %H:%M UTC")
    ));
    let date = div()
        .id(SharedString::from(format!(
            "board-pr-date-{}",
            pull_request_key(item)
        )))
        .flex_none()
        .text_size(crate::typography::text_xs())
        .text_color(theme.text_muted)
        .tooltip(widgets::text_tooltip(exact))
        .child(SharedString::from(compact_relative_time(
            timestamp,
            Utc::now(),
        )));
    let title = SharedString::from(single_line(&item.title));
    row.child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .h(px(20.0))
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        icon(request_glyph(item))
                            .size(px(16.0))
                            .flex_none()
                            .text_color(request_color(item, theme)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "pull-request-title-{}",
                                pull_request_key(item)
                            )))
                            .debug_selector(|| "pull-request-title".to_string())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::ui_rems(PR_ROW_TITLE_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_strong)
                            .tooltip(widgets::text_tooltip(title.clone()))
                            .child(SensitiveText::new(title)),
                    )
                    .child(date),
            )
            .child(
                div()
                    .h(px(18.0))
                    .pl(px(24.0))
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(Theme::SPACE_MD))
                    .child(render_pr_meta(item, tight, removal, theme))
                    .when(!tight, |el| el.child(render_diff_stats(item, theme))),
            ),
    )
    .child(star)
    .into_any_element()
}

fn status_description(item: &ChangeRequestListItem) -> String {
    match item.state {
        ChangeRequestState::Merged => return "Merged".into(),
        ChangeRequestState::Closed => return "Closed".into(),
        ChangeRequestState::Open => {}
    }
    let assessment = Facts::from_item(item).assess();
    let mut labels = vec![if item.is_draft { "Draft" } else { "Open" }];
    labels.extend(assessment.blockers.iter().map(|blocker| blocker.label()));
    if item.review_decision == ChangeRequestReviewDecision::Approved {
        labels.push("Approved");
    }
    labels.extend(
        assessment
            .attention
            .iter()
            .filter(|reason| {
                **reason != zuse_protocol::change_request_assessment::AttentionReason::FailingCi
            })
            .map(|reason| reason.label()),
    );
    labels.join(" · ")
}

/// The row's status line. Tight rows leave Draft to the glyph.
fn row_status(item: &ChangeRequestListItem, tight: bool) -> String {
    match item.state {
        ChangeRequestState::Merged => return "Merged".into(),
        ChangeRequestState::Closed => return "Closed".into(),
        ChangeRequestState::Open => {}
    }
    let assessment = Facts::from_item(item).assess();
    let mut labels: Vec<_> = assessment
        .blockers
        .iter()
        .filter(|blocker| **blocker != Blocker::FailingCi)
        .map(|blocker| blocker.label())
        .collect();
    if item.is_draft && !tight {
        labels.insert(0, "Draft");
    }
    if item.review_decision == ChangeRequestReviewDecision::Approved {
        labels.push("Approved");
    }
    labels.extend(
        assessment
            .attention
            .iter()
            .filter(|reason| {
                **reason != zuse_protocol::change_request_assessment::AttentionReason::FailingCi
            })
            .map(|reason| reason.label()),
    );
    labels.join(" · ")
}

/// The CI state, then the head commit unless the row is tight (its tooltip
/// keeps the full commit either way).
fn row_ci_label(item: &ChangeRequestListItem, tight: bool) -> String {
    if tight || item.head_ref_oid.is_empty() {
        item.ci.state.label().to_owned()
    } else {
        format!(
            "{} · {}",
            item.ci.state.label(),
            item.head_ref_oid.chars().take(7).collect::<String>()
        )
    }
}

/// The row's second line: author, number, CI and status. It never wraps;
/// the status gives way first, then the CI label, when space runs short.
fn render_pr_meta(
    item: &ChangeRequestListItem,
    tight: bool,
    removal: Option<String>,
    theme: &Theme,
) -> AnyElement {
    let assessment = Facts::from_item(item).assess();
    let status = row_status(item, tight);
    let tone = if item.mergeability == ChangeRequestMergeability::Conflicting {
        theme.danger_muted
    } else if item.review_decision == ChangeRequestReviewDecision::ChangesRequested {
        theme.warning
    } else {
        theme.text_muted
    };
    let dot = || {
        div()
            .flex_none()
            .text_color(theme.text_muted.opacity(0.6))
            .child("·")
    };
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .flex_nowrap()
        .items_center()
        .gap(px(6.0))
        .text_size(crate::typography::text_xs())
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.0))
                .max_w(px(160.0))
                .min_w_0()
                .child(super::pull_request_media::avatar_with_url(
                    &item.author.login,
                    item.author.avatar_url.as_deref(),
                    format!("pr-list-author-{}", pull_request_key(item)).into(),
                    16.0,
                    theme,
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text_muted)
                        .child(if item.author.login.is_empty() {
                            "Unknown author".to_owned()
                        } else {
                            item.author.login.clone()
                        }),
                ),
        )
        .child(
            div()
                .flex_none()
                .child(crate::change_requests::pull_request_list_badge(
                    SharedString::from(format!("board-pr-badge-{}", pull_request_key(item))),
                    item,
                    theme,
                )),
        )
        .map(|el| {
            // Why it left the queue says what its checks would say.
            if let Some(text) = removal {
                return el.child(
                    div()
                        .id(SharedString::from(format!(
                            "pr-left-queue-{}",
                            pull_request_key(item)
                        )))
                        .flex_shrink(1.0)
                        .min_w_0()
                        .truncate()
                        .text_color(theme.danger_muted)
                        .tooltip(widgets::text_tooltip(format!("Left the queue: {text}")))
                        .child(SensitiveText::new(text)),
                );
            }
            el.child(
                div()
                    .id(SharedString::from(format!(
                        "pr-ci-{}",
                        pull_request_key(item)
                    )))
                    .debug_selector(|| "pr-row-ci".into())
                    .flex_shrink(1.0)
                    .min_w_0()
                    .truncate()
                    .text_color(match item.ci.state {
                        CiState::Failed => theme.danger_muted,
                        CiState::Passed => theme.success_muted,
                        _ => theme.text_muted,
                    })
                    .tooltip(widgets::text_tooltip(format!(
                        "{} · Commit: {}\n{}\nNext: {}",
                        item.ci.state.label(),
                        if item.head_ref_oid.is_empty() {
                            "unavailable"
                        } else {
                            &item.head_ref_oid
                        },
                        assessment
                            .missing
                            .iter()
                            .map(|missing| missing.label())
                            .collect::<Vec<_>>()
                            .join(" · "),
                        assessment
                            .actions
                            .first()
                            .map_or("No action suggested", |action| action.label())
                    )))
                    .child(row_ci_label(item, tight)),
            )
            .when(!status.is_empty(), |el| {
                el.child(dot()).child(
                    div()
                        .flex_shrink(1.0)
                        .min_w_0()
                        .truncate()
                        .text_color(tone)
                        .child(status.trim_start_matches("Open · ").to_string()),
                )
            })
        })
        .into_any_element()
}

fn render_diff_stats(item: &ChangeRequestListItem, theme: &Theme) -> AnyElement {
    let exact = SharedString::from(format!(
        "{} additions, {} deletions",
        item.additions, item.deletions
    ));
    div()
        .id(SharedString::from(format!(
            "pull-request-diff-{}",
            pull_request_key(item)
        )))
        .debug_selector(|| "pull-request-diff".to_string())
        .flex()
        .items_center()
        .gap(px(8.0))
        .font_family(theme.font_mono.clone())
        .text_size(crate::typography::text_xs())
        .tooltip(widgets::text_tooltip(exact))
        .child(
            div()
                .text_color(theme.success_muted)
                .child(SharedString::from(format!(
                    "+{}",
                    format_compact_count(item.additions)
                ))),
        )
        .child(
            div()
                .text_color(theme.danger_muted)
                .child(SharedString::from(format!(
                    "−{}",
                    format_compact_count(item.deletions)
                ))),
        )
        .into_any_element()
}

fn eligible_desktop_devices(devices: &[Device]) -> Vec<Device> {
    let mut devices: Vec<_> = devices
        .iter()
        .filter(|device| !matches!(device.platform.as_str(), "ios" | "android"))
        .cloned()
        .collect();
    devices.sort_by(|left, right| {
        left.created_at
            .cmp(&right.created_at)
            .then_with(|| left.id.cmp(&right.id))
    });
    devices
}

fn normalized_target_device(
    target: Option<&str>,
    devices: &[Device],
    local_id: Option<&str>,
) -> Option<String> {
    let target = target?;
    if local_id == Some(target) {
        return None;
    }

    // The local row is inserted before the first device snapshot is emitted.
    // Until it arrives, keep the selection instead of judging an empty or
    // partial pre-sync list as authoritative.
    let local_is_present = local_id
        .is_some_and(|local_id| devices.iter().any(|device| device.id.as_str() == local_id));
    if !local_is_present
        || devices.iter().any(|device| {
            device.id == target && !matches!(device.platform.as_str(), "ios" | "android")
        })
    {
        Some(target.to_string())
    } else {
        None
    }
}

/// A project folder on a device.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ProjectRef {
    path: String,
    device: String,
}

#[derive(Debug, PartialEq, Eq)]
enum ContextProject {
    /// The sidebar names a project whose row has not synced yet.
    Waiting,
    Project(ProjectRef),
    None,
}

/// Where the board is opened from: the sidebar's project, else the open
/// session's project.
fn context_project(state: &AppState, space_filter: Option<&str>) -> ContextProject {
    let project = |id: &str| {
        state
            .spaces
            .iter()
            .find(|space| space.id == id)
            .map(|space| ProjectRef {
                path: space.path.clone(),
                device: space.device_id.clone(),
            })
    };
    if let Some(id) = space_filter {
        let Some(space) = state.spaces.iter().find(|space| space.id == id) else {
            return ContextProject::Waiting;
        };
        let members = state.project_members(space);
        let local = state.local_device_id.as_deref().or_else(|| {
            state
                .engine()
                .map(|engine| engine.engine_info().device_id.as_str())
        });
        let selected = state
            .selected_chat_row()
            .and_then(|chat| chat.space_id.as_deref())
            .and_then(|id| members.iter().find(|member| member.id == id).copied());
        let preferred = selected
            .or_else(|| {
                members
                    .iter()
                    .copied()
                    .find(|member| local == Some(member.device_id.as_str()) && member.git_detected)
            })
            .unwrap_or(space);
        return ContextProject::Project(ProjectRef {
            path: preferred.path.clone(),
            device: preferred.device_id.clone(),
        });
    }
    state
        .selected_chat_row()
        .and_then(|chat| chat.space_id.as_deref())
        .and_then(project)
        .map_or(ContextProject::None, ContextProject::Project)
}

/// Git projects to try when nothing points at one: this device's first,
/// most recent session activity first. Bounded: each costs a lookup.
fn recent_git_projects(state: &AppState, local: &str) -> Vec<ProjectRef> {
    let mut projects: Vec<_> = state
        .spaces
        .iter()
        .filter(|space| space.git_detected)
        .map(|space| {
            let active = state
                .chats
                .iter()
                .filter(|chat| chat.space_id.as_deref() == Some(space.id.as_str()))
                .filter_map(|chat| chat.last_message_at)
                .max()
                .unwrap_or(space.created_at);
            (
                space.device_id != local,
                space.device_id != local && !state.device_online(&space.device_id, Utc::now()),
                std::cmp::Reverse(active),
                space,
            )
        })
        .collect();
    projects.sort_by(|a, b| (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)));
    let mut seen = HashSet::new();
    let (primary, alternatives): (Vec<_>, Vec<_>) = projects
        .into_iter()
        .partition(|(.., space)| seen.insert(zuse_protocol::view::project_key(space)));
    primary
        .into_iter()
        .chain(alternatives)
        .take(4)
        .map(|(.., space)| ProjectRef {
            path: space.path.clone(),
            device: space.device_id.clone(),
        })
        .collect()
}

fn repository_menu_label(theme: &Theme, label: &str) -> gpui::Div {
    widgets::section_label(theme, label.to_owned())
        .py(px(4.0))
        .text_size(crate::typography::text_xs())
}

/// A page-level failure as a toast: its title and explanation.
fn toast_page_error(error: &PullRequestsPageError, suffix: Option<&str>, cx: &mut gpui::App) {
    let (title, body) = error_copy(error);
    let message = match suffix {
        Some(suffix) => format!("{title}. {body} {suffix}"),
        None => format!("{title}. {body}"),
    };
    crate::toast::error(cx, message);
}

fn valid_repository_filter(value: &str) -> bool {
    let parts: Vec<_> = value.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && *part != "."
                && *part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}

fn params_for_target(target: Option<&str>) -> serde_json::Value {
    match target {
        Some(target) => serde_json::json!({ "targetDeviceId": target }),
        None => serde_json::json!({}),
    }
}

fn selected_device_name(state: &AppState, target: Option<&str>) -> String {
    target
        .or(state.local_device_id.as_deref())
        .and_then(|id| state.device_name(id))
        .map(single_line)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "This device".to_string())
}

fn map_rpc_error(error: &RpcError, target_name: &str) -> PullRequestsPageError {
    match error {
        RpcError::Capability(code) if code == capability_errors::PULL_REQUESTS_CLI_UNAVAILABLE => {
            PullRequestsPageError::CliUnavailable
        }
        RpcError::Capability(code) if code == capability_errors::PULL_REQUESTS_CLI_OUTDATED => {
            PullRequestsPageError::CliOutdated
        }
        RpcError::Capability(code) if code == capability_errors::PULL_REQUESTS_AUTHENTICATION => {
            PullRequestsPageError::Authentication
        }
        RpcError::Capability(code) if code == capability_errors::PULL_REQUESTS_RATE_LIMITED => {
            PullRequestsPageError::RateLimited
        }
        RpcError::UnknownMethod(_) => {
            PullRequestsPageError::UpdateRequired(target_name.to_string())
        }
        RpcError::Capability(_)
        | RpcError::BadParams(_)
        | RpcError::Failed(_)
        | RpcError::Transport(_)
        | RpcError::Closed => PullRequestsPageError::Network,
    }
}

fn error_copy(error: &PullRequestsPageError) -> (String, String) {
    match error {
        PullRequestsPageError::CliUnavailable => (
            "GitHub CLI isn’t available on this device".into(),
            "Install gh and sign in to view your pull requests.".into(),
        ),
        PullRequestsPageError::CliOutdated => (
            "GitHub CLI on this device is out of date".into(),
            "Update gh, then refresh this page.".into(),
        ),
        PullRequestsPageError::Authentication => (
            "Sign in to GitHub on this device".into(),
            "Run gh auth login, then refresh this page.".into(),
        ),
        PullRequestsPageError::RateLimited => (
            "GitHub’s rate limit was reached".into(),
            "Requests are paused for 15 minutes. Your loaded results stay available.".into(),
        ),
        PullRequestsPageError::Network => (
            "Couldn’t load pull requests".into(),
            "Check the repository name and your connection, then try again.".into(),
        ),
        PullRequestsPageError::RemoteOffline(name) => (
            format!("{name} is offline"),
            "Reconnect the device and try again.".into(),
        ),
        PullRequestsPageError::UpdateRequired(name) => (
            format!("Update Zuse on {name}"),
            "This device doesn’t support pull requests yet.".into(),
        ),
    }
}

fn platform_icon(platform: &str) -> &'static str {
    match platform {
        "macos" | "darwin" => icons::LAPTOP,
        _ => icons::MONITOR,
    }
}

pub(crate) fn relative_time(timestamp: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = now.signed_duration_since(timestamp).num_seconds().max(0);
    let (amount, unit) = if seconds < 60 {
        return "just now".into();
    } else if seconds < 3_600 {
        (seconds / 60, "minute")
    } else if seconds < 86_400 {
        (seconds / 3_600, "hour")
    } else if seconds < 604_800 {
        (seconds / 86_400, "day")
    } else if seconds < 2_592_000 {
        (seconds / 604_800, "week")
    } else if seconds < 31_536_000 {
        (seconds / 2_592_000, "month")
    } else {
        (seconds / 31_536_000, "year")
    };
    format!("{amount} {unit}{} ago", if amount == 1 { "" } else { "s" })
}

/// Ages for headers, short but spelled: `5 min ago`, `3 hr ago`, `2 d ago`,
/// `2 wk ago`, `3 mo ago`, `1 yr ago`.
pub(crate) fn short_relative_time(timestamp: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = now.signed_duration_since(timestamp).num_seconds().max(0);
    let (amount, unit) = if seconds < 60 {
        return "just now".into();
    } else if seconds < 3_600 {
        (seconds / 60, "min")
    } else if seconds < 86_400 {
        (seconds / 3_600, "hr")
    } else if seconds < 604_800 {
        (seconds / 86_400, "d")
    } else if seconds < 2_592_000 {
        (seconds / 604_800, "wk")
    } else if seconds < 31_536_000 {
        (seconds / 2_592_000, "mo")
    } else {
        (seconds / 31_536_000, "yr")
    };
    format!("{amount} {unit} ago")
}

/// Short ages for rows: `5m`, `3h`, `2d`, `8w`, `9mo`, `1y`. Months take
/// `mo` so they never read as minutes.
fn compact_relative_time(timestamp: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = now.signed_duration_since(timestamp).num_seconds().max(0);
    if seconds < 60 {
        "now".into()
    } else if seconds < 3_600 {
        format!("{}m", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h", seconds / 3_600)
    } else if seconds < 604_800 {
        format!("{}d", seconds / 86_400)
    } else if seconds < 2_592_000 {
        format!("{}w", seconds / 604_800)
    } else if seconds < 31_536_000 {
        format!("{}mo", seconds / 2_592_000)
    } else {
        format!("{}y", seconds / 31_536_000)
    }
}

fn format_compact_count(value: u64) -> String {
    if value < 1_000 {
        value.to_string()
    } else if value < 1_000_000 {
        let tenths = value / 100;
        if tenths % 10 == 0 {
            format!("{}k", value / 1_000)
        } else {
            format!("{}.{:01}k", value / 1_000, tenths % 10)
        }
    } else {
        let tenths = value / 100_000;
        if tenths % 10 == 0 {
            format!("{}m", value / 1_000_000)
        } else {
            format!("{}.{:01}m", value / 1_000_000, tenths % 10)
        }
    }
}

fn single_line(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

async fn fetch_page(
    engine: &crate::state::EngineHandle,
    params: serde_json::Value,
    executor: gpui::BackgroundExecutor,
) -> Result<ChangeRequestPage, RpcError> {
    let value = crate::pull_request_detail::read_request(
        engine,
        methods::LIST_CHANGE_REQUEST_PAGE,
        params,
        executor,
    )
    .await?;
    serde_json::from_value(value).map_err(|error| RpcError::Failed(error.to_string()))
}

fn settle_snapshot<T>(
    snapshot: &mut Vec<T>,
    result: Result<Vec<T>, PullRequestsPageError>,
) -> PullRequestsLoadState {
    match result {
        Ok(items) => {
            *snapshot = items;
            PullRequestsLoadState::Ready
        }
        Err(error) => PullRequestsLoadState::Failed(error),
    }
}

/// Room above the page title, below the titlebar row.
pub(crate) const PR_HEADER_TOP: f32 = 20.0;

/// The repository picker's rows: one line of small text each, like the
/// board's other menus.
const PICKER_COMPACT_ROW: f32 = 28.0;
/// A heading in the repository picker: 4px above, 16px line, 4px below.
const PICKER_HEADING: f32 = 24.0;

/// The GitHub avatar of `repository`'s owner (`owner/name`).
fn owner_avatar_url(repository: Option<&str>) -> Option<String> {
    let owner = repository?.split('/').next()?;
    let valid = !owner.is_empty()
        && owner
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    valid.then(|| format!("https://avatars.githubusercontent.com/{owner}?s=64"))
}

/// A 16pt rounded avatar. Initials stand in while it loads and if it
/// can't be fetched, never underneath it, so nothing shows through.
fn avatar_tile(url: String, name: &str, theme: &Theme) -> AnyElement {
    let initials: String = name
        .rsplit('/')
        .next()
        .unwrap_or(name)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    let fill = theme.ink(0.08);
    let text = theme.text_muted;
    let tile = move || {
        div()
            .size(px(16.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .bg(fill)
            .text_size(px(7.5))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(text)
            .child(initials.clone())
            .into_any_element()
    };
    div()
        .size(px(16.0))
        .flex_none()
        .rounded(px(4.0))
        .overflow_hidden()
        .child(
            gpui::img(SharedString::from(url))
                .size(px(16.0))
                .rounded(px(4.0))
                .object_fit(gpui::ObjectFit::Cover)
                .with_loading(tile.clone())
                .with_fallback(tile),
        )
        .into_any_element()
}

//! Coordinator chrome; commands use the same engine authority as external clients.
use super::zapper_forms::{Form, Kind, ZapperAfter};
use super::*;
use zuse_protocol::presentation::zapper_panel::{
    ZAPPER_SECTIONS, ZapperPage, ZapperPanelTabs, ZapperTab, finished_zapper_threads,
};
use zuse_protocol::zappers::*;

#[derive(Default)]
pub(super) struct ZapperUi {
    pub(super) enabled_scope: Option<String>,
    snapshot: bool,
    /// The key of the computer the Zapper pages, dialogs and panel act on:
    /// the one a Zapper menu or the new Zapper picker named, else the
    /// computer in front ("" is this computer).
    pub(super) computer: String,
    /// New Zapper or Zapper settings. Outlives the route so Back returns to the draft.
    pub(super) page: Option<Form>,
    pub(super) dialog: Option<Form>,
    /// The New Zapper dropdown that is open, and its highlighted row.
    pub(super) form_menu: popover::Popup<super::zapper_forms::FormMenu>,
    pub(super) form_menu_active: usize,
    /// Only the coordinator whose details the user opened owns a pane.
    pub(super) panel_chat: Option<String>,
    panel_width: Option<f32>,
    pub(super) identity_hovered: bool,
    pub(super) tabs: ZapperPanelTabs,
    /// The Zapper `tabs` belong to; another Zapper starts on a bare Overview.
    tabs_zapper: Option<String>,
    /// The strip's `…` menu.
    overflow: popover::Popup<()>,
    /// Scroll of the open tabs, so a newly shown tab is brought into view.
    open_scroll: gpui::ScrollHandle,
    /// Parsed Drive documents by path, with the version and LRU tick they were parsed/used at.
    documents:
        std::collections::HashMap<String, (u32, u64, std::sync::Arc<crate::markdown::BlockTree>)>,
    documents_tick: u64,
    pub(super) issues: Option<Entity<zuse_viewport::zapper_issues::IssuePanel>>,
    /// The issue surface's selection when it last notified. Only a change
    /// in it is the surface opening an issue; its other notifications (a
    /// hover, a sync, the click that opened a pull request) leave the active
    /// tab alone, since the surface keeps its last issue while another tab
    /// shows.
    issue_followed: Option<String>,
    pub(super) pull_request_page: Option<(
        String,
        Entity<crate::pull_request_detail::PullRequestDetailPage>,
    )>,
    pull_request_subscription: Option<Subscription>,
    files: Vec<ZapperFile>,
    /// The Zapper `files` came from, kept while a reload is in flight.
    files_zapper: Option<String>,
    /// Drive's open folders and selected row, for the Zapper in `tree_zapper`.
    tree_open: std::collections::BTreeSet<String>,
    tree_selected: Option<String>,
    tree_zapper: Option<String>,
    /// The created folders of the Zapper Drive last showed.
    tree_folders: Vec<String>,
    /// Keyboard focus of the file tree: arrows move, Enter opens, F2 moves,
    /// Delete deletes.
    tree_focus: Option<FocusHandle>,
    /// Threads just archived here. The engine applies it on its next pass, a
    /// few seconds later; until then the row should already be gone.
    archiving: std::collections::HashMap<String, std::time::Instant>,
    /// The Threads tab's "Finished" group (released threads) is expanded.
    finished_open: bool,
    /// Right-click menu of a sidebar Zapper row: its id and where it opened.
    /// The Zapper row menu: (computer key, Zapper id, window position).
    pub(super) menu: popover::Popup<(String, String, Point<Pixels>)>,
    /// The menu row (Slack or Discord) whose submenu is open.
    pub(super) open_submenu: Option<u8>,
    pub(super) submenu: super::submenu::Submenu,
    /// The Zapper waiting on "Delete Zapper?" confirmation.
    pub(super) delete_confirm: Option<String>,
    pub(super) automations: super::automations::zapper::ZapperAutomations,
    pub(super) loaded: Option<(String, u32, u32)>,
    events: Vec<ZapperEvent>,
    loading: bool,
    pub(super) pending: bool,
    pub(super) retry: Option<ZapperCommand>,
    /// Set while the issue panel hands a command to `send_zapper_command`, so
    /// only its own results close or fail its editor.
    pub(super) issue_command: bool,
    confirm_delete: bool,
}
fn action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    theme: &Theme,
    callback: impl Fn(&mut Shell, &gpui::ClickEvent, &mut Window, &mut Context<Shell>) + 'static,
    cx: &mut Context<Shell>,
) -> AnyElement {
    div()
        .id(id.into())
        .px(px(8.0))
        .py(px(5.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .text_size(crate::typography::ui_rems(12.0))
        .text_color(theme.text)
        .hover(|s| s.bg(theme.accent.opacity(0.12)))
        .child(label.into())
        .on_click(cx.listener(callback))
        .into_any_element()
}

fn section(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .pb(px(4.0))
        .text_size(crate::typography::ui_rems(11.0))
        .text_color(theme.text_faint)
        .child(text.into())
}
fn muted(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .py(px(4.0))
        .text_size(crate::typography::ui_rems(12.0))
        .text_color(theme.text_faint)
        .child(text.into())
}
#[allow(clippy::too_many_arguments)]
fn list_row(
    id: impl Into<SharedString>,
    glyph: &'static str,
    tint: gpui::Hsla,
    title: String,
    trailing: Option<String>,
    theme: &Theme,
    callback: impl Fn(&mut Shell, &gpui::ClickEvent, &mut Window, &mut Context<Shell>) + 'static,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let id: SharedString = id.into();
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .role(gpui::Role::Button)
        .aria_label(SharedString::from(title.clone()))
        .mx(px(-8.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .text_size(crate::typography::ui_rems(12.5))
        .text_color(theme.text)
        .hover(|d| d.bg(theme.element_hover))
        .child(icon(glyph).size(px(13.0)).flex_none().text_color(tint))
        .child(div().flex_1().min_w_0().truncate().child(title))
        .when_some(trailing, |d, t| {
            d.child(
                div()
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(theme.text_faint)
                    .child(t),
            )
        })
        .on_click(cx.listener(callback))
        .into_any_element()
}

fn thread_action(
    id: String,
    glyph: &'static str,
    label: &'static str,
    theme: &Theme,
    callback: impl Fn(&mut Shell, &gpui::ClickEvent, &mut Window, &mut Context<Shell>) + 'static,
    cx: &mut Context<Shell>,
) -> AnyElement {
    // GPUI paints an SVG with the icon's own text colour, never its
    // parent's, so the colour and its hover state sit on the icon itself.
    let group = SharedString::from(format!("{id}-action"));
    div()
        .id(SharedString::from(id))
        .group(group.clone())
        .role(gpui::Role::Button)
        .aria_label(label)
        .size(px(24.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .bg(gpui::rgb(0x242424))
        .cursor_pointer()
        .tip(label)
        .child(
            icon(glyph)
                .size(px(13.0))
                .text_color(theme.text_muted)
                .group_hover(group, |s| s.text_color(theme.text_strong)),
        )
        .on_click(cx.listener(move |this, event, window, cx| {
            cx.stop_propagation();
            callback(this, event, window, cx)
        }))
        .into_any_element()
}

pub(super) use super::zapper_avatar::{zapper_avatar, zapper_mascot};

const ZAPPER_PANEL_WIDTH: f32 = 408.0;
const ZAPPER_PANEL_MIN: f32 = 300.0;
pub(super) struct ZapperPaneResize;

impl Shell {
    fn zapper_panel_max(&self, cx: &App) -> f32 {
        let available = self.chat_surface.read(cx).main_target_width(0., cx);
        (available - CHAT_PANEL_MIN)
            .max(ZAPPER_PANEL_MIN)
            .min(available)
    }

    pub(super) fn zapper_panel_width(&self, cx: &App) -> f32 {
        self.zapper_ui
            .panel_width
            .unwrap_or(ZAPPER_PANEL_WIDTH)
            .min(self.zapper_panel_max(cx))
    }

    pub(super) fn on_zapper_pane_drag(
        &mut self,
        event: &gpui::DragMoveEvent<ZapperPaneResize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let max = self.zapper_panel_max(cx);
        if max <= ZAPPER_PANEL_MIN || self.zapper_ui.panel_chat.is_none() {
            return;
        }
        let width = f32::from(window.viewport_size().width - event.event.position.x);
        self.zapper_ui.panel_width = Some(width.clamp(ZAPPER_PANEL_MIN, max));
        cx.notify();
    }

    pub(super) fn zapper_pane_handle(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        (self.zapper_panel_max(cx) > ZAPPER_PANEL_MIN).then(|| {
            self.resize_handle(
                "zapper-pane-resize",
                PaneResizeKind::Zapper,
                || ZapperPaneResize,
                |shell, _| shell.zapper_ui.panel_width = None,
                cx,
            )
            .left(px(-PANE_RESIZE_HITBOX_HALF_WIDTH))
        })
    }
}

/// The Zapper's own files in the order they matter to a person. Drive names
/// them by role above the tree, which then holds only what was added.
const ABOUT_FILES: [&str; 8] = [
    "INSTRUCTIONS.md",
    "SOUL.md",
    "USER.md",
    "MEMORY.md",
    "NOTES.md",
    "DIGEST.md",
    "AGENTS.md",
    "WORKERS.md",
];

fn drive_rows(
    files: &[ZapperFile],
    folders: &[String],
    open: &std::collections::BTreeSet<String>,
) -> Vec<zuse_protocol::presentation::zapper_files::FileRow> {
    let mut rows = zuse_protocol::presentation::zapper_files::tree_rows(files, folders, open);
    rows.retain(|row| !row.reserved);
    rows
}

#[test]
fn drive_names_every_reserved_file_once() {
    let mut about = ABOUT_FILES;
    let mut reserved = zuse_protocol::zappers::RESERVED_FILES;
    about.sort();
    reserved.sort();
    assert_eq!(about, reserved);
    let open = std::collections::BTreeSet::new();
    assert!(drive_rows(&[], &[], &open).is_empty());
    let rows = drive_rows(&[], &["reports".into()], &open);
    assert_eq!(rows.len(), 1);
}

/// A document worth listing: seeded placeholders stay empty, and the
/// instructions file only appears once rewritten. Until then it holds just
/// the purpose the Overview already shows.
#[cfg(feature = "appshots-fixture")]
fn is_document(file: &ZapperFile) -> bool {
    (file.path != "INSTRUCTIONS.md" || file.version > 1) && !file.content.trim().is_empty()
}

fn section_icon(tab: ZapperTab) -> &'static str {
    match tab {
        ZapperTab::Overview => icons::WIDGET,
        ZapperTab::Issues => icons::CHECKLIST,
        ZapperTab::Threads => icons::CHAT_ROUND_LINE,
        ZapperTab::Drive => icons::FOLDER_OPEN,
        ZapperTab::History => icons::HISTORY,
    }
}

/// Side of a collapsed section button.
const SECTION_BUTTON: f32 = 28.0;

/// Gap between section buttons.
const SECTION_GAP: f32 = 2.0;

/// Width of the expanded section button, sized for the longest visible
/// label so the group keeps one width whichever section is open.
fn section_width(visible: &[ZapperTab]) -> f32 {
    let label = visible.iter().map(|t| t.label_width()).fold(0.0, f32::max);
    // Padding, the 13px icon and the gap before the label.
    10.0 + 13.0 + 6.0 + label + 10.0
}

/// The newest version of `path`; history listings carry several.
fn latest_file<'a>(files: &'a [ZapperFile], path: &str) -> Option<&'a ZapperFile> {
    files
        .iter()
        .filter(|f| f.path == path)
        .max_by_key(|f| f.version)
}

/// The tab label for `url`: `#123`.
fn pull_request_label(url: &str) -> String {
    format!("#{}", url.rsplit('/').next().unwrap_or(""))
}

/// Where one Zapper conversation stands: the shared mark every surface
/// draws (`zuse_protocol::presentation::zapper_threads`).
use zuse_protocol::presentation::zapper_threads::ThreadMark as ThreadPhase;
use zuse_viewport::zapper_issues::desktop_thread_label as thread_label;

/// What the main pane shows for a selected Zapper thread that has no
/// conversation to render yet, instead of an empty transcript.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ThreadPlaceholder {
    /// Waiting for a running thread to finish; `position` 1 starts next.
    Queued { objective: String, position: u32 },
    /// Delegated and starting: the engine hasn't reported its chat yet.
    Starting { objective: String },
}

pub(super) fn thread_placeholder(
    zappers: &[Zapper],
    chat_exists: impl Fn(&str) -> bool,
    selected: &str,
) -> Option<ThreadPlaceholder> {
    let worker = zappers
        .iter()
        .flat_map(|z| &z.workers)
        .find(|w| w.chat_id == selected)?;
    match worker.queue_position {
        Some(position) => Some(ThreadPlaceholder::Queued {
            objective: worker.objective.clone(),
            position,
        }),
        None if !chat_exists(selected) => Some(ThreadPlaceholder::Starting {
            objective: worker.objective.clone(),
        }),
        None => None,
    }
}

fn thread_phase(status: zuse_protocol::ChatIndicator, started: bool) -> ThreadPhase {
    zuse_protocol::presentation::zapper_threads::thread_mark(false, Some(status), started)
}

/// Side of the status slot on a Zapper row.
const MARK: f32 = 12.0;

/// The Zapper row's own busy loader, in the status slot.
fn working_loader(key: String, theme: &Theme) -> AnyElement {
    div()
        .size(px(MARK))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(crate::loaders::retro_loader(
            key,
            10.0,
            theme.loader_glyph(),
        ))
        .into_any_element()
}

impl ChatSurface {
    /// The placeholder for the selected Zapper thread, when it has no
    /// conversation yet (queued, or delegated and still starting).
    pub(super) fn selected_thread_placeholder(&self, cx: &App) -> Option<ThreadPlaceholder> {
        if !self.local_state.read(cx).zappers_enabled(cx) {
            return None;
        }
        let state = self.source().read(cx);
        let selected = state.selected_chat.as_deref()?;
        // A cloud thread's computer that is asleep (or out of reach) shows
        // the thread from its saved history, never as "Starting".
        if state.on_saved_history() {
            return None;
        }
        thread_placeholder(
            &state.zappers,
            |id| state.chats.iter().any(|c| c.id == id),
            selected,
        )
    }

    pub(super) fn render_thread_placeholder(
        &self,
        placeholder: ThreadPlaceholder,
        cx: &App,
    ) -> AnyElement {
        let theme = Theme::of(cx);
        let (glyph, heading, line, objective) = match placeholder {
            ThreadPlaceholder::Queued {
                objective,
                position,
            } => (
                icons::STATUS_QUEUED,
                "Queued",
                if position == 1 {
                    "Starts when a thread finishes. It's next in line.".to_owned()
                } else {
                    format!("Starts when a thread finishes. It's number {position} in line.")
                },
                objective,
            ),
            ThreadPlaceholder::Starting { objective } => (
                icons::CLOCK_CIRCLE,
                "Starting",
                "This thread's chat appears once it starts.".to_owned(),
                objective,
            ),
        };
        const OBJECTIVE: usize = 800;
        let objective = if objective.chars().count() > OBJECTIVE {
            format!("{}…", objective.chars().take(OBJECTIVE).collect::<String>())
        } else {
            objective
        };
        div()
            .debug_selector(|| "zapper-thread-placeholder".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.0))
            .child(
                div()
                    .max_w(px(460.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(crate::typography::ui_rems(14.0))
                            .text_color(theme.text_strong)
                            .child(icon(glyph).size(px(14.0)).text_color(theme.text_muted))
                            .child(heading),
                    )
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(13.0))
                            .text_color(theme.text_muted)
                            .child(line),
                    )
                    .child(
                        div()
                            .mt(px(4.0))
                            .p(px(12.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.border)
                            .text_size(crate::typography::ui_rems(12.5))
                            .text_color(theme.text)
                            .child(objective),
                    ),
            )
            .into_any_element()
    }
}

impl Shell {
    pub(super) fn front_zapper_chat(&self, cx: &App) -> Option<String> {
        self.chat(cx)
            .front
            .cloud()
            .map(|view| view.read(cx).target.initial_session.clone())
            .or_else(|| self.front_source(cx).read(cx).selected_chat.clone())
    }

    pub(super) fn selected_zapper(&self, cx: &App) -> Option<Zapper> {
        if !self.state.read(cx).zappers_enabled(cx) {
            return None;
        }
        // The conversation in front, on this computer or another (a cloud
        // Zapper's computer included), whose state knows its Zapper.
        selected_zapper(self.conversation_state(cx).read(cx))
    }
}

/// Open decisions plus issues the Zapper handed to the user.
pub(super) fn waiting_items(zapper: &Zapper) -> usize {
    let decisions = zapper.decisions.iter().filter(|d| d.answer.is_none());
    let issues = zapper
        .issues
        .iter()
        .filter(|i| i.details.status == ZapperIssueStatus::NeedsYou);
    decisions.count() + issues.count()
}

/// The Zapper whose coordinator chat is selected, if any.
pub(super) fn selected_zapper(state: &AppState) -> Option<Zapper> {
    state
        .coordinator_for_chat(state.selected_chat.as_deref()?)
        .cloned()
}

impl Shell {
    pub(super) fn experimental_settings(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use settings::widgets;
        let theme = Theme::of(cx).for_settings_surface();
        let scope = self.state.read(cx).experiment_scope();
        let enabled = self.state.read(cx).zappers_enabled(cx);
        let toggle = widgets::toggle_switch(&theme, enabled, "experimental-zappers")
            .id("experimental-zappers-toggle")
            .debug_selector(|| "experimental-zappers-toggle".into())
            .role(gpui::Role::Switch)
            .aria_label("Zappers")
            .aria_toggled(if enabled {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .when(scope.is_none(), |toggle| toggle.opacity(0.4))
            .when_some(scope, |toggle, scope| {
                toggle
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.state.read(cx).experiment_scope().as_ref() != Some(&scope) {
                            return;
                        }
                        settings::update(settings::SavePolicy::Immediate, cx, |settings| {
                            if !settings.experimental_zappers.remove(&scope) {
                                settings.experimental_zappers.insert(scope.clone());
                            }
                        });
                        cx.notify();
                    }))
            });
        let row = widgets::card_row(&theme, true)
            .child(widgets::row_copy(&theme, "Zappers", "Show Zappers in the sidebar. Turning this off hides them without stopping their work."))
            .child(toggle);
        let rail_enabled = self.settings.experimental_navigation_rail;
        let rail_toggle =
            widgets::toggle_switch(&theme, rail_enabled, "experimental-navigation-rail")
                .id("experimental-navigation-rail-toggle")
                .debug_selector(|| "experimental-navigation-rail-toggle".into())
                .role(gpui::Role::Switch)
                .aria_label("Navigation rail")
                .aria_toggled(if rail_enabled {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .on_click(cx.listener(|this, _, _, cx| {
                    let next = !this.settings.experimental_navigation_rail;
                    this.settings.experimental_navigation_rail = next;
                    this.sidebar_controls
                        .update(cx, |controls, cx| controls.set_stacked(next, cx));
                    this.schedule_save(cx);
                    cx.notify();
                }));
        let rail_row = widgets::card_row(&theme, false)
            .child(widgets::row_copy(
                &theme,
                "Navigation rail",
                "Show an icon rail beside the sidebar for sections, settings, and account controls.",
            ))
            .child(rail_toggle);
        div().id("experimental-settings").size_full().overflow_y_scroll()
            .child(widgets::settings_page_column(window)
                .child(widgets::section_title(&theme, "Experimental", "Try features that are still in development. Your choices apply on this computer."))
                .child(widgets::section_card(&theme).child(row).child(rail_row)))
            .into_any_element()
    }

    pub(super) fn hidden_zapper_entry(&self, entry: &NavEntry, cx: &App) -> bool {
        let state = self.state.read(cx);
        !state.zappers_enabled(cx)
            && match entry {
                NavEntry::NewZapper => true,
                NavEntry::Chat(id) => state.is_zapper_chat(id),
                NavEntry::ComputerChat(target) => self
                    .computers
                    .client_of(&target.computer)
                    .is_some_and(|source| source.read(cx).is_zapper_chat(&target.chat)),
                _ => false,
            }
    }

    pub(super) fn reconcile_zapper_experiment(&mut self, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.reconcile_zapper_watches(cx));
        let scope = self
            .state
            .read(cx)
            .experiment_scope()
            .filter(|scope| settings::zappers_enabled(scope, cx));
        if self.zapper_ui.enabled_scope != scope {
            if self.zapper_ui.enabled_scope.is_some() {
                for page in self.zapper_ui.tabs.open_tabs().to_vec() {
                    self.release_zapper_page(&page, cx);
                }
                self.close_zapper_menu(cx);
                self.hide_usage_dashboard(cx);
                self.usage_dashboard = None;
                self.zapper_ui = ZapperUi::default();
            }
            self.zapper_ui.enabled_scope = scope;
        }
        if self.zapper_ui.enabled_scope.is_some() {
            return;
        }
        if self.settings_return_route == Route::Zapper {
            self.settings_return_route = Route::Chat;
        }
        if matches!(self.route, Route::Zapper) {
            self.set_route(Route::Chat, cx);
        }
        if let Some(front) = self.front_chat(cx)
            && self.front_source(cx).read(cx).is_zapper_chat(&front.chat)
        {
            self.show_front(super::front_conversation::Front::Canvas, cx);
        }
    }

    pub(super) fn new_zapper_selected(&self, _cx: &App) -> bool {
        self.creating_zapper()
    }

    /// The Zapper pages act on a cloud Zapper's own computer, connected:
    /// its engine answers them directly, as this computer's does.
    pub(super) fn zapper_computer_live(&self, cx: &App) -> bool {
        self.zapper_ui
            .computer
            .starts_with(crate::computers::CLOUD_PREFIX)
            && self
                .computers
                .client_of(&self.zapper_ui.computer)
                .is_some_and(|client| {
                    let client = client.read(cx);
                    client.engine().is_some()
                        && client.connection == crate::state::ConnectionStatus::Ready
                })
    }

    /// The state of the computer the Zapper pages and panel act on.
    pub(super) fn zapper_state(&self, _cx: &App) -> Entity<AppState> {
        self.computers
            .client_of(&self.zapper_ui.computer)
            .unwrap_or_else(|| self.state.clone())
    }

    pub(super) fn zapper_sidebar_heading(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        spaces::sidebar_section_heading(theme, "Zappers", "sidebar-zappers-label")
            .child(self.new_zapper_button(theme, cx))
            .into_any_element()
    }

    /// The New Zapper button in the list's heading.
    pub(super) fn new_zapper_button(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        spaces::sidebar_header_button("new-zapper", icons::PLUS, theme)
            .debug_selector(|| "new-zapper".into())
            .aria_label("New Zapper")
            .when(self.new_zapper_selected(cx), |d| d.bg(theme.bg_selected))
            .tip("New Zapper")
            .on_click(cx.listener(|this, _, _, cx| this.pick_new_zapper_computer(cx)))
            .into_any_element()
    }

    /// The Zappers `state`'s computer lists, archived ones left out.
    pub(super) fn listed_zappers<'a>(
        &self,
        state: &'a AppState,
    ) -> impl Iterator<Item = &'a Zapper> {
        let supported = state
            .engine()
            .is_some_and(|e| e.engine_info().supports(zuse_protocol::zappers::CAPABILITY));
        state.zappers.iter().filter(move |zapper| {
            supported
                && zapper.status != ZapperStatus::Archived
                && (self.sidebar_owns_device(state, &zapper.config.home_device_id)
                    || state.cloud_zapper_workspaces.contains_key(&zapper.id))
        })
    }

    /// `on`'s Zapper rows: drawn from its state, and every listener acts on
    /// that computer.
    pub(super) fn render_zapper_sidebar_rows(
        &mut self,
        on: &RowComputer,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state_entity = on.source.client(cx);
        let state = state_entity.read(cx);
        let zappers: Vec<_> = self.listed_zappers(state).cloned().collect();
        if zappers.is_empty() {
            return Empty.into_any_element();
        }
        // A Zapper page owns the main area, so no conversation reads as current.
        let creating = self.creating_zapper();
        let front = self.front_chat(cx).filter(|_| !creating);
        let mut list = div()
            .flex()
            .flex_col()
            .px(px(8.0))
            .pb(px(8.0))
            .gap(px(SIDEBAR_LIST_GAP));
        for zapper in zappers {
            let id = zapper.coordinator_chat_id.clone();
            // A cloud Zapper's conversation is on its own computer, read
            // there like any other computer's chat.
            let cloud = state
                .cloud_zapper_workspaces
                .get(&zapper.id)
                .map(|workspace| crate::computers::cloud_key(workspace));
            let lives_on = cloud.as_deref().unwrap_or(on.key.as_str());
            let home = cloud
                .as_deref()
                .and_then(|key| self.computers.client_of(key))
                .map(|client| client.read(cx))
                .unwrap_or(state);
            let selected = front
                .as_ref()
                .filter(|front| front.computer == lives_on || front.computer == on.key)
                .map(|front| front.chat.clone());
            let active = selected.as_deref() == Some(id.as_str())
                || zapper
                    .previous_coordinator_chats
                    .iter()
                    .any(|c| Some(c) == selected.as_ref())
                || zapper
                    .workers
                    .iter()
                    .any(|worker| Some(&worker.chat_id) == selected.as_ref());
            let needs = waiting_items(&zapper);
            let waiting = if needs == 1 {
                "1 thing waiting for you".to_owned()
            } else {
                format!("{needs} things waiting for you")
            };
            // Stays lit while its right-click menu is open.
            let menu_open = self
                .zapper_ui
                .menu
                .get()
                .is_some_and(|(computer, menu_zapper, _)| {
                    computer == &on.key && menu_zapper == &zapper.id
                });
            let face = super::zapper_avatar::zapper_face_in(home, &zapper);
            // The row reflects both the coordinator and delegated work. A
            // quiet Zapper is just its face and name.
            use zuse_protocol::presentation::zapper_mascots::Mood;
            let working = matches!(face.mood, Mood::Working | Mood::Delegating);
            let news: Option<SharedString> = if zapper.status != ZapperStatus::Active {
                Some(format!("{:?}", zapper.status).into())
            } else if needs > 0 {
                Some(waiting.clone().into())
            } else if working || matches!(face.mood, Mood::Blocked | Mood::Offline) {
                Some(face.mood.label().into())
            } else {
                None
            };
            let hover = format!("sidebar-zapper-{}-{}", on.key, zapper.id);
            let background = if active {
                crate::theme::glass_selected_bg()
            } else if menu_open {
                theme.glass_hover()
            } else {
                crate::motion::hover_blend(
                    &hover,
                    theme.glass_hover().opacity(0.),
                    theme.glass_hover(),
                )
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!("zapper-{}", zapper.id)))
                    .debug_selector({
                        let id = zapper.id.clone();
                        move || format!("sidebar-zapper-{id}")
                    })
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(format!(
                        "{}, {}",
                        zapper.config.name,
                        face.mood.label()
                    )))
                    .h(px(52.0))
                    .px(px(8.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .rounded(px(10.0))
                    .cursor_pointer()
                    .bg(background)
                    .on_hover(crate::motion::hover_listener(hover))
                    .child(zapper_mascot(&face, 36.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::typography::ui_rems(14.0))
                                    .line_height(crate::typography::ui_rems(20.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(if active {
                                        theme.text_strong
                                    } else {
                                        theme.text
                                    })
                                    .child(zapper.config.name.clone()),
                            )
                            .children(news.map(|news| {
                                div()
                                    .truncate()
                                    .text_size(crate::typography::text_xs())
                                    .line_height(crate::typography::ui_rems(16.0))
                                    .text_color(theme.text_muted)
                                    .child(news)
                            })),
                    )
                    // A custom picture can't show the mascot's working animation.
                    .when(working && face.image.is_some(), |d| {
                        let selector = format!("zapper-working-{}", zapper.id);
                        d.child(
                            div()
                                .debug_selector(move || selector.clone())
                                .flex_none()
                                .child(working_loader(
                                    format!("zapper-working-{}", zapper.id),
                                    theme,
                                )),
                        )
                    })
                    .when(needs > 0, |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!(
                                    "zapper-decisions-{}",
                                    zapper.id
                                )))
                                .debug_selector({
                                    let id = zapper.id.clone();
                                    move || format!("sidebar-zapper-attention-{id}")
                                })
                                .aria_label(SharedString::from(waiting.clone()))
                                .tip(waiting.clone())
                                .size(px(MARK))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(div().size(px(6.0)).rounded_full().bg(theme.warning)),
                        )
                    })
                    .on_click({
                        let computer = on.key.clone();
                        cx.listener(move |this, _, _, cx| {
                            this.open_zapper_chat_on(&computer, id.clone(), cx)
                        })
                    })
                    .on_mouse_down(MouseButton::Right, {
                        let zapper_id = zapper.id.clone();
                        let computer = on.key.clone();
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            if this.zapper_ui.menu.is_open() {
                                this.slack_links.menu_closed();
                            }
                            this.discord_links.menu_opened(window, cx);
                            this.zapper_ui.open_submenu = None;
                            this.zapper_ui.submenu.reset();
                            this.zapper_ui.menu.open((
                                computer.clone(),
                                zapper_id.clone(),
                                event.position,
                            ));
                            cx.stop_propagation();
                            cx.notify();
                        })
                    }),
            );
        }
        list.into_any_element()
    }

    /// Archived threads leave every Zapper list and live under Archived.
    fn zapper_thread_archived(&self, chat: &str, cx: &App) -> bool {
        self.zapper_thread_archived_in(self.zapper_state(cx).read(cx), chat)
    }

    /// [`Self::zapper_thread_archived`] for a thread on the computer whose
    /// state is `state`.
    fn zapper_thread_archived_in(&self, state: &AppState, chat: &str) -> bool {
        state.chat_is_archived(chat)
            || self
                .zapper_ui
                .archiving
                .get(chat)
                .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(10))
    }

    /// The Zapper a thread works for, if any.
    pub(super) fn zapper_of_thread(&self, chat_id: &str, cx: &App) -> Option<Zapper> {
        if !self.state.read(cx).zappers_enabled(cx) {
            return None;
        }
        self.zapper_state(cx)
            .read(cx)
            .zappers
            .iter()
            .find(|z| z.workers.iter().any(|w| w.chat_id == chat_id))
            .cloned()
    }

    pub(super) fn close_zapper_menu(&mut self, cx: &mut Context<Self>) {
        self.zapper_ui.submenu.reset();
        if self.zapper_ui.menu.is_open() {
            self.slack_links.menu_closed();
            self.discord_links.menu_closed();
        }
        if self.zapper_ui.menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.zapper_ui.menu);
            cx.notify();
        }
    }

    /// Escape closes the panel's `…` menu, the Zapper menu, then its delete
    /// confirmation.
    pub(super) fn dismiss_zapper_overlay(&mut self, cx: &mut Context<Self>) -> bool {
        if self.zapper_ui.overflow.is_open() {
            self.close_zapper_overflow(cx);
            return true;
        }
        if self.zapper_ui.menu.is_open() {
            self.close_zapper_menu(cx);
            return true;
        }
        if self.zapper_ui.delete_confirm.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn zapper_overlay_open(&self) -> bool {
        self.zapper_ui.menu.get().is_some()
            || self.zapper_ui.overflow.get().is_some()
            || self.zapper_ui.delete_confirm.is_some()
    }

    /// The settings page of `zapper` closes when the Zapper itself goes away.
    fn after_removing(&self, zapper: &Zapper) -> ZapperAfter {
        if self
            .zapper_ui
            .page
            .as_ref()
            .is_some_and(|page| page.id == zapper.id)
        {
            ZapperAfter::LeavePage
        } else {
            ZapperAfter::Stay
        }
    }

    pub(super) fn render_zapper_overlays(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.state.read(cx).zappers_enabled(cx) {
            return Vec::new();
        }
        let theme = Theme::of(cx).for_popup();
        let zappers = self.zapper_state(cx).read(cx).zappers.clone();
        let mut overlays = Vec::new();
        if let Some((computer, zapper_id, position)) = self.zapper_ui.menu.get().cloned() {
            let menu_zappers = self
                .row_computer(&computer, cx)
                .map(|on| on.source.read(cx).zappers.clone())
                .unwrap_or_default();
            match menu_zappers.iter().find(|z| z.id == zapper_id).cloned() {
                Some(zapper) => {
                    let row = |key: &str, glyph: &'static str, label: &str, danger: bool| {
                        let tone = if danger {
                            theme.danger
                        } else {
                            theme.text_muted
                        };
                        popover::menu_row(&theme, false, format!("zapper-menu-{key}-{zapper_id}"))
                            .id(SharedString::from(format!("zapper-menu-{key}")))
                            .when(danger, |d| d.text_color(theme.danger))
                            .child(icon(glyph).size(px(16.0)).text_color(tone))
                            .child(SharedString::from(label.to_owned()))
                    };
                    // Each action runs where the Zapper lives: this shell for
                    // this computer, that computer's chat surface for another.
                    // Teammates may message a team Zapper and start threads;
                    // only its owner changes, links or deletes it.
                    let owner = self.state.read(cx).owns_zapper(&zapper.id);
                    let z = zapper.clone();
                    let on = computer.clone();
                    let new_thread = row("thread", icons::PLUS, "New thread", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.close_zapper_menu(cx);
                            let z = z.clone();
                            this.on_zapper_computer(&on, cx, move |this, cx| {
                                this.open_zapper_dialog(z, Kind::Thread(None), cx)
                            });
                        }),
                    );
                    let z = zapper.clone();
                    let on = computer.clone();
                    let settings = row("settings", icons::SETTINGS, "Settings", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.close_zapper_menu(cx);
                            let z = z.clone();
                            this.on_zapper_computer(&on, cx, move |this, cx| {
                                this.open_zapper_editor(z, cx)
                            });
                        }),
                    );
                    let z = zapper.clone();
                    let on = computer.clone();
                    let archive = row(
                        "archive",
                        icons::ARCHIVE_MINIMALISTIC,
                        "Archive with threads",
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_zapper_menu(cx);
                        let z = z.clone();
                        this.on_zapper_computer(&on, cx, move |this, cx| {
                            let after = this.after_removing(&z);
                            this.send_zapper_command(
                                z.id.clone(),
                                Some(z.revision),
                                ZapperAction::SetStatus {
                                    status: ZapperStatus::Archived,
                                },
                                after,
                                cx,
                            );
                        });
                    }));
                    let z = zapper.clone();
                    let on = computer.clone();
                    let delete = row("delete", icons::TRASH_BIN_MINIMALISTIC, "Delete…", true)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_zapper_menu(cx);
                            let id = z.id.clone();
                            this.on_zapper_computer(&on, cx, move |this, cx| {
                                this.zapper_ui.delete_confirm = Some(id);
                                cx.notify();
                            });
                        }));
                    use super::submenu::{
                        SubmenuHost, ZAPPER_MENU_ROW_DISCORD, ZAPPER_MENU_ROW_SLACK,
                    };
                    self.slack_links.set_computer(&computer);
                    let slack = self.render_slack_trigger(
                        SubmenuHost::Zapper,
                        &zapper.coordinator_chat_id,
                        self.zapper_ui.open_submenu == Some(ZAPPER_MENU_ROW_SLACK),
                        &theme,
                        cx,
                    );
                    let host = SubmenuHost::Zapper;
                    let new_thread = self.submenu_hover_row(host, 0, new_thread, cx);
                    let settings = self.submenu_hover_row(host, 1, settings, cx);
                    let archive = self.submenu_hover_row(host, 2, archive, cx);
                    let slack = self.submenu_hover_row(host, ZAPPER_MENU_ROW_SLACK, slack, cx);
                    // A bot answers through the cloud, so only a Zapper on a
                    // cloud computer can have one.
                    let discord = self
                        .state
                        .read(cx)
                        .cloud_zapper_workspaces
                        .contains_key(&zapper.id)
                        .then(|| {
                            let open = self.zapper_ui.open_submenu == Some(ZAPPER_MENU_ROW_DISCORD);
                            let row = self.render_discord_trigger(&zapper.id, open, &theme, cx);
                            self.submenu_hover_row(host, ZAPPER_MENU_ROW_DISCORD, row, cx)
                        });
                    let delete = self.submenu_hover_row(host, 4, delete, cx);
                    let menu = popover::popover_card(&theme)
                        .w(px(216.0))
                        .flex()
                        .flex_col()
                        .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            // The open submenu floats outside this card.
                            if this
                                .zapper_ui
                                .submenu
                                .bounds
                                .is_some_and(|bounds| bounds.contains(&event.position))
                            {
                                return;
                            }
                            this.close_zapper_menu(cx)
                        }))
                        .child(new_thread)
                        .when(owner, |menu| {
                            menu.child(settings)
                                .when(zapper.status != ZapperStatus::Archived, |menu| {
                                    menu.child(archive)
                                })
                                .child(slack)
                                .children(discord)
                                .child(popover::menu_separator())
                                .child(delete)
                        })
                        .into_any_element();
                    overlays.push(popover::menu_at(
                        "zapper-context-menu",
                        position,
                        menu,
                        self.zapper_ui.menu.closing_since(),
                    ));
                }
                // The Zapper vanished under the open menu.
                None => self.close_zapper_menu(cx),
            }
        }
        if let Some(zapper_id) = self.zapper_ui.delete_confirm.clone() {
            let Some(zapper) = zappers.into_iter().find(|z| z.id == zapper_id) else {
                self.zapper_ui.delete_confirm = None;
                return overlays;
            };
            let name = crate::transcript::single_line(&zapper.config.name);
            let card = popover::dialog_card(&theme)
                .child(popover::dialog_title(&theme, "Delete Zapper?"))
                .child(div().mt(px(6.0)).child(popover::dialog_body(
                    &theme,
                    format!(
                        "\u{201C}{name}\u{201D} stops and is removed. Its threads, documents and repository files are kept."
                    ),
                )))
                .child(
                    popover::dialog_footer(&theme)
                        .child(
                            popover::btn_ghost(
                                &theme,
                                &tr(cx, msg::common::cancel),
                                "delete-zapper-cancel",
                            )
                            .id("delete-zapper-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zapper_ui.delete_confirm = None;
                                cx.notify();
                            })),
                        )
                        .child(
                            popover::btn_danger(&theme, "Delete")
                                .id("delete-zapper-confirm")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.zapper_ui.delete_confirm = None;
                                    let after = this.after_removing(&zapper);
                                    this.send_zapper_command(
                                        zapper.id.clone(),
                                        Some(zapper.revision),
                                        ZapperAction::Delete,
                                        after,
                                        cx,
                                    );
                                })),
                        ),
                )
                .into_any_element();
            overlays.push(popover::modal("delete-zapper-dialog", viewport, card));
        }
        overlays
    }

    pub(super) fn archive_zapper_thread(
        &mut self,
        zapper: &Zapper,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.zapper_ui.pending {
            return;
        }
        // By id: a queued thread has no chat row yet.
        let viewing =
            self.zapper_state(cx).read(cx).selected_chat.as_deref() == Some(chat_id.as_str());
        // Don't leave the user on a thread that just left the list.
        if viewing {
            self.open_chat(zapper.coordinator_chat_id.clone(), cx);
        }
        self.zapper_ui
            .archiving
            .insert(chat_id.clone(), std::time::Instant::now());
        self.send_zapper_command(
            zapper.id.clone(),
            Some(zapper.revision),
            ZapperAction::ArchiveWorker { chat_id },
            ZapperAfter::Stay,
            cx,
        );
        cx.notify();
    }

    /// The Zapper's threads as every list shows them
    /// ([`super::zapper_thread_strip::zapper_thread_entries`]), on the
    /// computer its pages act on; `hide_archived` leaves archived ones out.
    fn zapper_thread_list(
        &self,
        zapper: &Zapper,
        hide_archived: bool,
        cx: &App,
    ) -> Vec<super::zapper_thread_strip::ThreadEntry> {
        let chats = self.zapper_state(cx);
        super::zapper_thread_strip::zapper_thread_entries(
            zapper,
            chats.read(cx),
            self.state.read(cx),
            |chat| hide_archived && self.zapper_thread_archived(chat, cx),
            cx,
        )
    }

    fn zapper_thread_phase(
        &self,
        chat: &str,
        cx: &App,
    ) -> (ThreadPhase, Option<zuse_protocol::AwaitingInputKind>) {
        zapper_thread_phase_in(self.zapper_state(cx).read(cx), chat)
    }

    /// Live run state of one thread, ignoring rows a crashed host left behind.
    fn zapper_thread_status(&self, chat: &str, cx: &App) -> Option<zuse_protocol::SessionStatus> {
        self.zapper_state(cx)
            .read(cx)
            .sessions
            .iter()
            .find(|s| s.chat_id == chat && (chrono::Utc::now() - s.updated_at).num_seconds() < 45)
            .map(|s| s.status.clone())
    }

    fn zapper_history_view(&self) -> bool {
        *self.zapper_ui.tabs.active() == ZapperPage::History
    }

    /// Show `page`, opening it as a tab when it is an issue, document, pull
    /// request or the history. Leaves the Zapper's settings if they are open.
    pub(super) fn show_zapper_page(&mut self, page: ZapperPage, cx: &mut Context<Self>) {
        if self.zapper_editor_open(cx) {
            self.zapper_ui.page = None;
        }
        let history = self.zapper_history_view();
        // Reopening a pull request reloads details that may be out of date.
        if let (ZapperPage::PullRequest(url), Some((loaded, existing))) =
            (&page, &self.zapper_ui.pull_request_page)
            && url == loaded
        {
            existing.update(cx, |existing, cx| existing.refresh_if_stale(cx));
        }
        self.zapper_ui.tabs.show(page);
        self.zapper_page_changed(history);
        self.reveal_active_zapper_tab();
        cx.notify();
    }

    /// Start a different Zapper's panel on a bare Overview, releasing what
    /// the previous one's tabs held.
    fn sync_zapper_tabs(&mut self, zapper_id: &str, cx: &mut Context<Self>) {
        if self.zapper_ui.tabs_zapper.as_deref() == Some(zapper_id) {
            return;
        }
        let history = self.zapper_history_view();
        for page in self.zapper_ui.tabs.open_tabs().to_vec() {
            self.release_zapper_page(&page, cx);
        }
        self.zapper_ui.tabs.reset();
        self.zapper_page_changed(history);
        self.zapper_ui.tabs_zapper = Some(zapper_id.to_owned());
    }

    /// A deleted Zapper's panel tabs, settings page and menus close: they
    /// release what they held, and the panel starts bare for the next one.
    pub(super) fn release_deleted_zapper_panel(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let deleted =
            |id: &Option<String>| id.as_deref().is_some_and(|id| state.zapper_deleted(id));
        let tabs = deleted(&self.zapper_ui.tabs_zapper);
        let page = deleted(&self.zapper_ui.page.as_ref().map(|page| page.id.clone()));
        let confirm = deleted(&self.zapper_ui.delete_confirm);
        if tabs {
            let history = self.zapper_history_view();
            for page in self.zapper_ui.tabs.open_tabs().to_vec() {
                self.release_zapper_page(&page, cx);
            }
            self.zapper_ui.tabs.reset();
            self.zapper_page_changed(history);
            self.zapper_ui.tabs_zapper = None;
            self.zapper_ui.panel_chat = None;
        }
        if confirm {
            self.zapper_ui.delete_confirm = None;
        }
        if page {
            self.leave_zapper_page(cx);
        }
    }

    /// A coordinator chat's opener (a pull request link, a subagent chip, a
    /// diff): show `page` as a tab in the Zapper panel, bringing the panel
    /// back if it was hidden.
    pub(super) fn show_in_zapper_panel(&mut self, page: ZapperPage, cx: &mut Context<Self>) {
        let Some(zapper) = self.selected_zapper(cx) else {
            return;
        };
        self.sync_zapper_tabs(&zapper.id, cx);
        self.zapper_ui.panel_chat = self.front_zapper_chat(cx);
        self.show_zapper_page(page, cx);
    }

    /// Close a tab and return to the page shown before it.
    pub(super) fn close_zapper_page(&mut self, page: &ZapperPage, cx: &mut Context<Self>) {
        let history = self.zapper_history_view();
        if self.zapper_ui.tabs.close(page) {
            self.release_zapper_page(page, cx);
            self.zapper_page_changed(history);
            self.reveal_active_zapper_tab();
            cx.notify();
        }
    }

    /// Bring the active tab into view; with a section active, return the
    /// open tabs to their start so a shrunk strip isn't left scrolled.
    fn reveal_active_zapper_tab(&self) {
        let tabs = &self.zapper_ui.tabs;
        let ix = tabs.open_tabs().iter().position(|p| tabs.is_active(p));
        if !tabs.open_tabs().is_empty() {
            self.zapper_ui.open_scroll.scroll_to_item(ix.unwrap_or(0));
        }
    }

    /// History lists every version, the other pages only the latest: moving
    /// in or out of it reloads the files.
    fn zapper_page_changed(&mut self, history: bool) {
        if history != self.zapper_history_view() {
            self.zapper_ui.loaded = None;
        }
    }

    fn close_zapper_overflow(&mut self, cx: &mut Context<Self>) {
        if self.zapper_ui.overflow.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.zapper_ui.overflow);
            cx.notify();
        }
    }

    /// Fixed section buttons, the open tabs, then the page actions and the
    /// `…` menu. Sections are icons; the current one shows its label at a
    /// fixed width so nothing after it moves when switching.
    fn zapper_tab_bar(
        &self,
        zapper: &Zapper,
        visible: &[ZapperTab],
        editing: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tabs = &self.zapper_ui.tabs;
        let expanded_section = tabs.expanded_section().filter(|_| !editing);
        let expanded_width = crate::typography::ui_rems(section_width(visible));
        let mut sections = div()
            .flex()
            .flex_none()
            .items_center()
            // Sized to its buttons: with an issue or pull request tab
            // active every section is an icon, and the tabs follow the
            // separator right after them instead of after reserved room.
            .gap(crate::typography::ui_rems(SECTION_GAP));
        for &tab in visible {
            let label = if tab == ZapperTab::Issues {
                "Work"
            } else {
                tab.label()
            };
            let expanded = Some(tab) == expanded_section;
            let active = expanded;
            let color = if active {
                super::tabs::active_tab_text_color(theme)
            } else {
                theme.text_muted
            };
            let button = crate::surface_chrome::workspace_tab(
                SharedString::from(format!("zapper-tab-{label}")),
                active,
                theme,
            )
            .role(gpui::Role::Tab)
            .aria_label(label)
            .aria_selected(active)
            .debug_selector(move || format!("zapper-tab-{label}"))
            .h(px(SECTION_BUTTON))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .cursor_pointer()
            .text_size(crate::typography::ui_rems(12.5))
            .text_color(color)
            .when(active, |d| d.font_weight(gpui::FontWeight::MEDIUM))
            .map(|d| {
                if tabs.open_tabs().is_empty() && !editing {
                    return d.px(px(8.)).child(div().whitespace_nowrap().child(label));
                }
                let d = d.child(
                    icon(section_icon(tab))
                        .size(px(13.))
                        .flex_none()
                        .text_color(color),
                );
                if expanded {
                    d.w(expanded_width)
                        .child(div().whitespace_nowrap().child(label))
                } else {
                    d.w(crate::typography::ui_rems(SECTION_BUTTON)).tip(label)
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.show_zapper_page(ZapperPage::Section(tab), cx);
            }));
            sections = sections.child(button);
        }

        let mut open = div()
            .id("zapper-open-tabs")
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(2.0))
            .overflow_x_scroll()
            .track_scroll(&self.zapper_ui.open_scroll);
        for page in tabs.open_tabs() {
            open = open.child(self.zapper_page_tab(
                zapper,
                page,
                !editing && tabs.is_active(page),
                theme,
                cx,
            ));
        }

        let icon_button = |id: &'static str, path: &'static str, tip: &'static str| {
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(tip)
                .size(px(SECTION_BUTTON))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(|d| d.bg(theme.element_hover))
                .tip(tip)
                .child(icon(path).size(px(13.0)).text_color(theme.text_muted))
        };
        let overflow_open = self.zapper_ui.overflow.get().is_some();
        let overflow = icon_button("zapper-more", icons::MORE_HORIZONTAL, "More")
            .debug_selector(|| "zapper-more".into())
            .aria_expanded(overflow_open)
            .when(overflow_open, |d| d.bg(theme.element_hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    window.prevent_default();
                    this.zapper_ui.overflow.note_trigger_press();
                }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if this.zapper_ui.overflow.take_press_was_open() {
                    this.close_zapper_overflow(cx);
                } else {
                    this.zapper_ui.overflow.open(());
                    cx.notify();
                }
            }));
        let overflow = if overflow_open {
            let closing = self.zapper_ui.overflow.closing_since();
            let menu = self.zapper_overflow_menu(zapper, theme, cx);
            overflow
                .relative()
                .child(popover::anchored_menu_below_end(
                    "zapper-more-menu",
                    menu,
                    closing,
                ))
                .into_any_element()
        } else {
            overflow.into_any_element()
        };
        let new_doc = zapper.clone();
        let edit = zapper.clone();
        let owner = self.state.read(cx).owns_zapper(&zapper.id);
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .h(px(40.0))
            .flex_none()
            .px(px(8.0))
            .border_b_1()
            .border_color(theme.border)
            .child(sections)
            .child(
                div()
                    .w(px(1.0))
                    .h(px(16.0))
                    .flex_none()
                    .mx(px(2.0))
                    .when(!tabs.open_tabs().is_empty(), |d| d.bg(theme.border)),
            )
            .child(open)
            .when(
                *tabs.active() == ZapperPage::Section(ZapperTab::Drive) && !editing,
                |d| {
                    let new_folder = new_doc.clone();
                    let (file_key, folder_key) = (new_doc.clone(), new_folder.clone());
                    let new_file =
                        move |this: &mut Shell, zapper: &Zapper, cx: &mut Context<Shell>| {
                            let file = ZapperFile {
                                item_id: None,
                                path: this.zapper_tree_prefix(),
                                ..Default::default()
                            };
                            this.open_zapper_dialog(zapper.clone(), Kind::File(file), cx)
                        };
                    let add_folder =
                        move |this: &mut Shell, zapper: &Zapper, cx: &mut Context<Shell>| {
                            let prefix = this.zapper_tree_prefix();
                            this.open_zapper_dialog(zapper.clone(), Kind::Folder(prefix), cx)
                        };
                    let activates = |event: &gpui::KeyDownEvent| {
                        matches!(event.keystroke.key.as_str(), "enter" | "space")
                    };
                    d.child(
                        icon_button("zapper-new-document", icons::DOCUMENT_ADD, "New file")
                            .tab_index(0)
                            .on_click(
                                cx.listener(move |this, _, _, cx| new_file(this, &new_doc, cx)),
                            )
                            .on_key_down(cx.listener(
                                move |this, event: &gpui::KeyDownEvent, _, cx| {
                                    if activates(event) {
                                        cx.stop_propagation();
                                        new_file(this, &file_key, cx)
                                    }
                                },
                            )),
                    )
                    .child(
                        icon_button("zapper-new-folder", icons::FOLDER_ADD, "New folder")
                            .tab_index(0)
                            .on_click(
                                cx.listener(move |this, _, _, cx| {
                                    add_folder(this, &new_folder, cx)
                                }),
                            )
                            .on_key_down(cx.listener(
                                move |this, event: &gpui::KeyDownEvent, _, cx| {
                                    if activates(event) {
                                        cx.stop_propagation();
                                        add_folder(this, &folder_key, cx)
                                    }
                                },
                            )),
                    )
                },
            )
            .child(overflow)
            .when(owner, |d| {
                d.child(
                    icon_button("zapper-edit", icons::PEN, "Edit Zapper")
                        .when(editing, |d| d.bg(theme.element_active))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.zapper_editor_open(cx) {
                                this.zapper_ui.page = None;
                                cx.notify();
                            } else {
                                this.open_zapper_editor(edit.clone(), cx);
                            }
                        })),
                )
            })
            .into_any_element()
    }

    /// One closable tab: a glyph, a short title and the shared close button.
    fn zapper_page_tab(
        &self,
        zapper: &Zapper,
        page: &ZapperPage,
        active: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let glyph = |path: &'static str| {
            icon(path)
                .size(px(13.0))
                .flex_none()
                .text_color(theme.text_muted)
                .into_any_element()
        };
        let (key, title, tip, leading) = match page {
            ZapperPage::Issue(id) => {
                let issue = zapper.issues.iter().find(|i| &i.id == id);
                (
                    format!("issue-{id}"),
                    issue.map_or_else(|| "New task".to_owned(), ZapperIssue::code),
                    issue.map(|i| i.details.title.clone()),
                    zuse_viewport::zapper_issues::status_icon(
                        issue.map_or(ZapperIssueStatus::Todo, |i| i.details.status),
                    )
                    .flex_none()
                    .into_any_element(),
                )
            }
            ZapperPage::File(path) => (
                format!("file-{path}"),
                path.clone(),
                None,
                glyph(icons::DOCUMENT),
            ),
            ZapperPage::PullRequest(url) => (
                format!("pr-{url}"),
                pull_request_label(url),
                Some(url.clone()),
                glyph(icons::PULL_REQUEST),
            ),
            ZapperPage::History => (
                "history".into(),
                "History".into(),
                None,
                glyph(icons::HISTORY),
            ),
            ZapperPage::Subagent(id) => {
                let tab = self.chat(cx).subagent_tabs.get(id);
                (
                    format!("subagent-{id}"),
                    tab.map_or_else(|| "Subagent".to_owned(), |t| t.title.to_string()),
                    tab.map(|t| t.title.to_string()),
                    glyph(icons::BOT),
                )
            }
            ZapperPage::Diff(id) => (
                format!("diff-{id}"),
                "Diff".into(),
                None,
                glyph(icons::GIT_COMPARE),
            ),
            ZapperPage::Section(_) => return Empty.into_any_element(),
        };
        let group = SharedString::from(format!("zapper-page-{key}"));
        let selector = group.to_string();
        let (show, close, middle) = (page.clone(), page.clone(), page.clone());
        crate::surface_chrome::workspace_tab(group.clone(), active, theme)
            .group(group.clone())
            .role(gpui::Role::Tab)
            .aria_label(SharedString::from(title.clone()))
            .aria_selected(active)
            .debug_selector(move || selector.clone())
            .cursor_pointer()
            .flex_none()
            .max_w(px(150.0))
            .h(px(SECTION_BUTTON))
            .pl(px(8.0))
            .pr(px(4.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(crate::typography::ui_rems(12.5))
            .text_color(if active {
                super::tabs::active_tab_text_color(theme)
            } else {
                theme.text_muted
            })
            .when(active, |d| d.font_weight(gpui::FontWeight::MEDIUM))
            .when_some(tip, |d, tip| {
                d.tip(tip)
                    .tooltip_show_delay(std::time::Duration::from_millis(350))
            })
            .child(leading)
            .child(div().min_w_0().truncate().child(title))
            .child(
                super::tabs::tab_close_button(
                    SharedString::from(format!("zapper-page-close-{key}")),
                    "Close tab",
                    false,
                    group,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_zapper_page(&close, cx);
                })),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_zapper_page(&middle, cx);
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.show_zapper_page(show.clone(), cx);
            }))
            .into_any_element()
    }

    /// The `…` menu: pages that don't need a permanent tab.
    fn zapper_overflow_menu(
        &self,
        zapper: &Zapper,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme.for_popup();
        let active = zapper.status == ZapperStatus::Active;
        let label = if active { "Pause" } else { "Resume" };
        let (id, revision) = (zapper.id.clone(), zapper.revision);
        // Pausing changes the Zapper: its owner's, never a teammate's.
        let pause = (matches!(zapper.status, ZapperStatus::Active | ZapperStatus::Paused)
            && self.state.read(cx).owns_zapper(&zapper.id))
        .then(|| {
            popover::menu_row(&theme, false, "zapper-pause")
                .id("zapper-pause")
                .debug_selector(|| "zapper-pause".into())
                .role(gpui::Role::MenuItem)
                .aria_label(label)
                .gap(px(10.0))
                .text_size(crate::typography::text_sm())
                .py(px(5.0))
                .child(
                    icon(if active { icons::STOP } else { icons::RESTART })
                        .size(px(14.0))
                        .flex_none()
                        .text_color(theme.text),
                )
                .child(div().flex_1().min_w_0().truncate().child(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_zapper_overflow(cx);
                    this.send_zapper_command(
                        id.clone(),
                        Some(revision),
                        ZapperAction::SetStatus {
                            status: if active {
                                ZapperStatus::Paused
                            } else {
                                ZapperStatus::Active
                            },
                        },
                        ZapperAfter::Stay,
                        cx,
                    )
                }))
        });
        let history = popover::menu_row(&theme, false, "zapper-more-history")
            .id("zapper-more-history-row")
            .debug_selector(|| "zapper-more-history-row".into())
            .role(gpui::Role::MenuItem)
            .aria_label("History")
            .gap(px(10.0))
            .text_size(crate::typography::text_sm())
            .py(px(5.0))
            .child(
                icon(icons::HISTORY)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text),
            )
            .child(div().flex_1().min_w_0().truncate().child("History"))
            .child(
                div()
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child("Document versions"),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_zapper_overflow(cx);
                this.show_zapper_page(ZapperPage::History, cx);
            }));
        let composer = self.conversation_composer(cx);
        let saved = composer.read(cx).offers_saved_items(cx).then(|| {
            popover::menu_row(&theme, false, "zapper-saved-items")
                .id("zapper-saved-items")
                .debug_selector(|| "zapper-saved-items".into())
                .role(gpui::Role::MenuItem)
                .aria_label("Saved logins and cards")
                .gap(px(10.0))
                .text_size(crate::typography::text_sm())
                .py(px(5.0))
                .child(
                    icon(icons::KEY_MINIMALISTIC)
                        .size(px(14.0))
                        .flex_none()
                        .text_color(theme.text),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child("Saved logins and cards"),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_zapper_overflow(cx);
                    composer.update(cx, |composer, cx| composer.open_saved_items(window, cx));
                }))
        });
        popover::popover_card(&theme)
            .w(px(240.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_zapper_overflow(cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .children(pause)
                    .child(history)
                    .children(saved),
            )
            .into_any_element()
    }

    pub(super) fn render_zapper_inspector(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Keep the inspector at its final layout width as it slides in.
        // Only the mask and the conversation column change size per frame.
        let full = self.zapper_panel_width(cx);
        let visible = self.chat_frame.right_override.unwrap_or(full);
        div()
            .relative()
            .overflow_hidden()
            .flex_none()
            .h_full()
            .w(px(visible))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(px(full))
                    .child(self.zapper_inspector_content(window, cx)),
            )
            .into_any_element()
    }

    fn zapper_inspector_content(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(zapper) = self.selected_zapper(cx) else {
            return Empty.into_any_element();
        };
        let theme = Theme::of(cx).clone();
        self.sync_zapper_tabs(&zapper.id, cx);
        let key = (zapper.id.clone(), zapper.revision, zapper.activity_revision);
        self.zapper_ui.snapshot = false;
        // A cloud Zapper's computer, once connected, is read live like any
        // computer's; its saved snapshot only stands in while it is not.
        let live = self.zapper_computer_live(cx);
        if !self.zapper_history_view()
            && !live
            && let Some(snapshot) = self.state.read(cx).cloud_zapper_snapshots.get(&zapper.id)
        {
            self.zapper_ui.snapshot = true;
            self.zapper_ui.files = snapshot.files.clone();
            self.zapper_ui.events = snapshot.events.clone();
            self.zapper_ui.files_zapper = Some(zapper.id.clone());
            self.zapper_ui.loaded = Some(key.clone());
        }
        if self.zapper_ui.loaded.as_ref() != Some(&key) && !self.zapper_ui.loading {
            if let Some(engine) = self.zapper_state(cx).read(cx).engine().cloned() {
                self.zapper_ui.loading = true;
                let requested_history = self.zapper_history_view();
                let requested_zapper = zapper.id.clone();
                let mut request = serde_json::json!({"zapperId":zapper.id,"targetDeviceId":zapper.config.home_device_id,"history":requested_history});
                let state = self.state.read(cx);
                if !live
                    && let Some(cloud) =
                        state
                            .cloud_zapper_workspaces
                            .get(&zapper.id)
                            .and_then(|workspace| {
                                zuse_protocol::zappers::CloudZapperTarget::computer(workspace)
                            })
                {
                    cloud.attach(
                        &mut request,
                        state.cloud_user_id(),
                        state.cloud_organization_id(),
                    );
                }
                cx.spawn(async move |this, cx| {
                    let result = engine
                        .client()
                        .call(zuse_protocol::control::ZAPPER_FILES, request.clone())
                        .await;
                    let events = engine
                        .client()
                        .call(zuse_protocol::control::ZAPPER_EVENTS, request)
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.zapper_ui.loading = false;
                        if let Ok(value) = events {
                            if let Ok(events) = serde_json::from_value(value) {
                                this.zapper_ui.events = events;
                            }
                        }
                        // A tab switch mid-flight wants the other file set;
                        // leaving `loaded` unset makes the next render fetch it.
                        if this.zapper_history_view() == requested_history
                            && let Ok(value) = result
                            && let Ok(files) = serde_json::from_value(value)
                        {
                            this.zapper_ui.files = files;
                            this.zapper_ui.files_zapper = Some(requested_zapper);
                            this.zapper_ui.loaded = Some(key);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        let files = if self.zapper_ui.files_zapper.as_deref() == Some(zapper.id.as_str()) {
            self.zapper_ui.files.clone()
        } else {
            vec![]
        };
        let visible = ZAPPER_SECTIONS;
        let editing = self.zapper_editor_open(cx);
        let tab_bar = self.zapper_tab_bar(&zapper, &visible, editing, &theme, cx);
        if editing {
            let editor = self.render_zapper_editor(&zapper, window, cx);
            return self.zapper_inspector_frame(&theme, tab_bar, editor);
        }
        // A subagent or a diff opened from the coordinator chat fills the
        // panel below its strip, as it would the surface host.
        let surface = match *self.zapper_ui.tabs.active() {
            ZapperPage::Subagent(id) => Some(RightSurface::Subagent(id)),
            ZapperPage::Diff(id) => Some(RightSurface::Diff(id)),
            _ => None,
        };
        if let Some(surface) = surface {
            let content = self
                .render_surface_body(surface, cx)
                .unwrap_or_else(|| Empty.into_any_element());
            return self.zapper_inspector_frame(&theme, tab_bar, content);
        }
        if let ZapperPage::PullRequest(url) = self.zapper_ui.tabs.active().clone() {
            let page = self
                .zapper_ui
                .pull_request_page
                .as_ref()
                .filter(|(loaded, _)| loaded == &url)
                .map(|(_, page)| page.clone());
            if let Some(page) = page {
                // Merge, Open on GitHub and the More menu, as in a chat's PR pane.
                let toolbar = page.update(cx, |page, cx| page.toolbar(cx));
                let mut content = div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(crate::surface_chrome::flowing_header().child(toolbar));
                if let Some(issue) = zapper
                    .issues
                    .iter()
                    .find(|i| i.pull_requests.iter().any(|p| p.url == url))
                {
                    let id = issue.id.clone();
                    let mut links = div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(16.))
                        .py(px(10.))
                        .child(action(
                            "pr-linked-issue",
                            format!("‹ {} · {}", issue.code(), issue.details.title),
                            &theme,
                            move |this, _, _, cx| {
                                this.show_zapper_page(ZapperPage::Issue(id.clone()), cx);
                            },
                            cx,
                        ));
                    if let Some(chat) = issue.threads.first().cloned() {
                        links = links.child(action(
                            "pr-linked-thread",
                            "Thread ↗",
                            &theme,
                            move |this, _, _, cx| this.open_chat(chat.clone(), cx),
                            cx,
                        ));
                    }
                    content = content.child(links);
                }
                return self.zapper_inspector_frame(
                    &theme,
                    tab_bar,
                    content.child(page).into_any_element(),
                );
            }
            let device = zapper.config.home_device_id.clone();
            // Page construction starts RPC reads. Defer it until this render
            // finishes, and keep it inside the Zapper inspector's own navigation.
            cx.defer_in(window, move |this, window, cx| {
                if *this.zapper_ui.tabs.active() != ZapperPage::PullRequest(url.clone())
                    || this
                        .zapper_ui
                        .pull_request_page
                        .as_ref()
                        .is_some_and(|(loaded, _)| loaded == &url)
                {
                    return;
                }
                let page = cx.new(|cx| {
                    crate::pull_request_detail::PullRequestDetailPage::new(
                        this.zapper_state(cx),
                        url.clone(),
                        Some(device),
                        this.pull_request_cache.clone(),
                        None,
                        window,
                        cx,
                    )
                });
                this.zapper_ui.pull_request_subscription =
                    Some(cx.observe(&page, |_, _, cx| cx.notify()));
                this.zapper_ui.pull_request_page = Some((url, page));
                cx.notify();
            });
            return self.zapper_inspector_frame(
                &theme,
                tab_bar,
                div()
                    .p(px(16.))
                    .text_color(theme.text_muted)
                    .child("Loading pull request…")
                    .into_any_element(),
            );
        }
        let body = match self.zapper_ui.tabs.active().clone() {
            ZapperPage::Section(ZapperTab::Overview) => {
                let header = self.zapper_overview(&zapper, &theme, cx);
                let work = self.zapper_issue_surface(&zapper, true, cx);
                // A task being written has the page to itself.
                let creating = self
                    .zapper_ui
                    .issues
                    .as_ref()
                    .is_some_and(|panel| panel.read(cx).creating());
                let repositories = (!creating)
                    .then(|| self.zapper_repositories(&zapper, &theme, cx))
                    .flatten();
                let snapshot = self.zapper_ui.snapshot;
                let automations = (!creating)
                    .then(|| self.zapper_automations_section(&zapper, snapshot, &theme, cx));
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(header)
                    .children(repositories)
                    .child(work)
                    .children(automations)
                    .into_any_element()
            }
            ZapperPage::Section(ZapperTab::Issues) | ZapperPage::Issue(_) => {
                self.zapper_issue_surface(&zapper, false, cx)
            }
            ZapperPage::Section(ZapperTab::Threads) => self.zapper_threads(&zapper, &theme, cx),
            ZapperPage::Section(ZapperTab::Drive) => self.zapper_drive(&zapper, &files, &theme, cx),
            ZapperPage::File(path) => {
                self.zapper_document(&zapper, &path, &files, &theme, window, cx)
            }
            ZapperPage::Section(ZapperTab::History)
            | ZapperPage::History
            | ZapperPage::PullRequest(_)
            | ZapperPage::Subagent(_)
            | ZapperPage::Diff(_) => self.zapper_history(&zapper, files, &theme, cx),
        };
        let body = div()
            .id("zapper-inspector-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(16.0))
            .py(px(16.0))
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(body)
            .into_any_element();
        self.zapper_inspector_frame(&theme, tab_bar, body)
    }

    /// The panel sits in the same inset card as a chat's right pane.
    fn zapper_inspector_frame(
        &self,
        theme: &Theme,
        tab_bar: AnyElement,
        body: AnyElement,
    ) -> AnyElement {
        let gutter = self.workspace_gutter();
        let card = div()
            .id("zapper-inspector")
            .debug_selector(|| "zapper-inspector".into())
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.panel_bg())
            .overflow_hidden()
            // The content row spans the window; clear the title bar's controls.
            .pt(px(Theme::TITLEBAR_HEIGHT - gutter))
            .map(|card| {
                if gutter > 0.0 {
                    Self::inset_pane_card(card)
                } else {
                    card.border_l_1().border_color(theme.border)
                }
            })
            .child(tab_bar)
            .when(self.zapper_ui.snapshot, |card| {
                card.child(muted("Saved snapshot", theme).px(px(18.)).py(px(4.)))
            })
            .child(body);
        div()
            .size_full()
            .flex_none()
            .map(|frame| Self::inset_pane_frame(frame, gutter))
            .child(card)
            .into_any_element()
    }

    fn zapper_issue_surface(
        &mut self,
        zapper: &Zapper,
        overview: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use zuse_viewport::zapper_issues::{IssueEvent, IssuePanel, RunState, ThreadState};
        if self.zapper_ui.issues.is_none() {
            let panel = cx.new(|_| IssuePanel::desktop(zapper.clone(), overview));
            cx.subscribe(&panel, |this, _, event, cx| match event {
                IssueEvent::Command(action, revision) => {
                    if let Some(zapper) = this.selected_zapper(cx) {
                        let mut action = action.clone();
                        if let ZapperAction::Delegate { model, .. } = &mut action {
                            *model = this.zapper_thread_model(&zapper, cx);
                        }
                        this.zapper_ui.issue_command = true;
                        this.send_zapper_command(
                            zapper.id,
                            Some(*revision),
                            action,
                            ZapperAfter::Stay,
                            cx,
                        );
                    }
                }
                IssueEvent::OpenThread(id) => {
                    if !this.open_cloud_zapper_chat(id, cx) {
                        this.open_chat(id.clone(), cx);
                    }
                }
                IssueEvent::OpenDocument(file) => {
                    this.show_zapper_page(ZapperPage::File(file.path.clone()), cx);
                }
                IssueEvent::OpenPullRequest(url) => {
                    this.show_zapper_page(ZapperPage::PullRequest(url.clone()), cx);
                }
                IssueEvent::NewThread => {
                    if let Some(zapper) = this.selected_zapper(cx) {
                        this.open_zapper_dialog(zapper, Kind::Thread(None), cx);
                    }
                }
                IssueEvent::ShowIssues => {
                    this.show_zapper_page(ZapperPage::Section(ZapperTab::Issues), cx);
                }
                IssueEvent::OpenDecision(id) => {
                    if let Some(zapper) = this.selected_zapper(cx)
                        && let Some(decision) =
                            zapper.decisions.iter().find(|d| &d.id == id).cloned()
                    {
                        this.open_zapper_dialog(zapper, Kind::Decision(decision), cx);
                    }
                }
            })
            .detach();
            // The surface opens issues itself (a list row, a relation, a new
            // issue). Each one becomes a tab instead of replacing the list.
            cx.observe(&panel, |this, panel, cx| {
                let selected = panel.read(cx).selected_id().map(str::to_owned);
                if selected != this.zapper_ui.issue_followed {
                    this.zapper_ui.issue_followed = selected.clone();
                    if let Some(id) = selected
                        && this.zapper_ui.tabs.active_issue() != Some(id.as_str())
                    {
                        this.show_zapper_page(ZapperPage::Issue(id), cx);
                    }
                }
                cx.notify();
            })
            .detach();
            self.zapper_ui.issues = Some(panel);
        }
        let panel = self.zapper_ui.issues.as_ref().unwrap().clone();
        // The tab decides which issue the shared surface shows.
        let wanted = self.zapper_ui.tabs.active_issue().map(str::to_owned);
        if panel.read(cx).selected_id() != wanted.as_deref() {
            panel.update(cx, |p, cx| match wanted {
                Some(id) => p.show_issue(id, cx),
                None => p.show_list(cx),
            });
        }
        let states: std::collections::HashMap<String, ThreadState> = self
            .zapper_thread_list(zapper, false, cx)
            .into_iter()
            .map(|entry| {
                let state = if self.zapper_thread_archived(&entry.chat_id, cx) {
                    ThreadState::Archived
                } else {
                    match entry.mark {
                        ThreadPhase::Working => ThreadState::Working,
                        ThreadPhase::NeedsYou => ThreadState::NeedsYou,
                        ThreadPhase::Failed => ThreadState::Failed,
                        ThreadPhase::NotStarted => ThreadState::NotStarted,
                        ThreadPhase::Queued | ThreadPhase::Done => ThreadState::Idle,
                    }
                };
                (entry.chat_id, state)
            })
            .collect();
        // Only a fresh session report confirms a run; a busy-looking row
        // without one is shown as unconfirmed, never as working.
        let runs: std::collections::HashMap<String, RunState> = zapper
            .workers
            .iter()
            .map(|w| w.chat_id.clone())
            .chain(std::iter::once(zapper.coordinator_chat_id.clone()))
            .filter_map(|chat| {
                use zuse_protocol::SessionStatus as S;
                let run = match self.zapper_thread_status(&chat, cx) {
                    Some(S::Working) => RunState::Running,
                    Some(S::AwaitingInput) => RunState::AwaitingInput,
                    Some(S::Errored) => RunState::Failed,
                    _ if matches!(self.zapper_thread_phase(&chat, cx).0, ThreadPhase::Working) => {
                        RunState::Unconfirmed
                    }
                    _ => return None,
                };
                Some((chat, run))
            })
            .collect();
        let user = self.zapper_state(cx).read(cx).auth_user().map(|user| {
            user.name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or(&user.email)
                .to_owned()
        });
        panel.update(cx, |p, cx| {
            p.thread_states(states, cx);
            p.run_states(runs, cx);
            p.user_name(user, cx);
            p.sync(zapper.clone(), overview, self.zapper_ui.pending, cx);
            p.files(self.zapper_ui.files.clone(), cx);
            p.thread_titles(
                self.zapper_state(cx)
                    .read(cx)
                    .chats
                    .iter()
                    .filter_map(|c| Some((c.id.clone(), c.title.clone()?)))
                    .collect(),
                cx,
            );
        });
        panel.into_any_element()
    }

    /// Status, pause control and purpose. The shared issue surface follows.
    fn zapper_overview(
        &mut self,
        zapper: &Zapper,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let working = self
            .zapper_thread_list(zapper, true, cx)
            .iter()
            .filter(|entry| entry.mark == ThreadPhase::Working)
            .count();
        let computer = self.state.read(cx).cloud_zapper_computer_status(&zapper.id);
        let (status_color, status) = match zapper.status {
            ZapperStatus::Active if working > 0 => (
                theme.success,
                if working == 1 {
                    "1 thread working".to_owned()
                } else {
                    format!("{working} threads working")
                },
            ),
            ZapperStatus::Active => (theme.success, "Active".to_owned()),
            ZapperStatus::Paused => (theme.warning, "Paused".to_owned()),
            ZapperStatus::Stopped => (theme.text_faint, "Stopped".to_owned()),
            ZapperStatus::Archived => (theme.text_faint, "Archived".to_owned()),
        };
        // Active is the normal state, so only work in progress and a stopped
        // Zapper get a status line. A cloud Zapper's computer always shows
        // whether it is starting, running, asleep or failed.
        let idle = zapper.status == ZapperStatus::Active && working == 0;
        let (status_color, status) = match computer {
            Some(computer) if idle => (
                if computer == zuse_protocol::zappers::ComputerStatus::Failed {
                    theme.danger
                } else {
                    status_color
                },
                computer.label().to_owned(),
            ),
            Some(computer) => (status_color, format!("{status} · {}", computer.label())),
            None => (status_color, status),
        };
        let idle = idle && computer.is_none();
        let tracked = zapper
            .issues
            .iter()
            .filter(|i| i.details.status != ZapperIssueStatus::Canceled)
            .count();
        let done = zapper
            .issues
            .iter()
            .filter(|i| i.details.status == ZapperIssueStatus::Done)
            .count();
        let progress = (tracked > 0).then(|| format!("{done} of {tracked} done"));
        let line = match (idle, progress) {
            (true, progress) => progress,
            (false, Some(progress)) => Some(format!("{status} · {progress}")),
            (false, None) => Some(status),
        };
        let face = super::zapper_avatar::zapper_face_in(self.zapper_state(cx).read(cx), zapper);
        let view = div()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(8.))
            .child(zapper_mascot(&face, 64.))
            .child(
                div()
                    .max_w_full()
                    .mt(px(12.))
                    .truncate()
                    .text_size(crate::typography::ui_rems(16.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child(zapper.config.name.clone()),
            )
            .when_some(line, |d, line| {
                d.child(
                    div()
                        .debug_selector(|| "zapper-overview-status".into())
                        .mt(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(crate::typography::ui_rems(12.))
                        .text_color(theme.text_muted)
                        .when(!idle, |d| {
                            d.child(div().size(px(6.)).rounded_full().bg(status_color))
                        })
                        .child(line),
                )
            })
            .when(!zapper.config.purpose.trim().is_empty(), |d| {
                d.child(
                    div()
                        .mt(px(10.))
                        .max_w(px(300.))
                        .text_center()
                        .text_size(crate::typography::ui_rems(12.5))
                        .line_height(crate::typography::ui_rems(18.0))
                        .text_color(theme.text_muted)
                        .line_clamp(3)
                        .child(zapper.config.purpose.clone()),
                )
            });
        // Issues and decisions waiting on the user are the Needs you section
        // of the shared issue surface below.
        view.into_any_element()
    }

    /// The repositories this Zapper works in, as a quiet line of chips.
    fn zapper_repositories(
        &mut self,
        zapper: &Zapper,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let names: Vec<(String, String)> = {
            let state = self.zapper_state(cx).read(cx);
            zapper
                .config
                .repositories
                .iter()
                .filter_map(|repository| {
                    let space = state.spaces.iter().find(|s| s.id == repository.space_id)?;
                    let name = space
                        .name
                        .clone()
                        .or_else(|| space.path.rsplit('/').next().map(str::to_owned))?;
                    Some((space.id.clone(), name))
                })
                .collect()
        };
        let chip = |id: SharedString| {
            div()
                .id(id)
                .h(px(24.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .rounded(px(6.0))
                .bg(theme.element_hover.opacity(0.6))
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text)
        };
        // Not every Zapper needs a repository; Edit adds one.
        if names.is_empty() {
            return None;
        }
        let mut chips = div().flex().flex_wrap().justify_center().gap(px(6.0));
        for (id, name) in names {
            chips = chips.child(
                chip(SharedString::from(format!("zapper-overview-repo-{id}")))
                    .child(
                        icon(icons::FOLDER)
                            .size(px(12.0))
                            .text_color(theme.text_muted),
                    )
                    .child(name),
            );
        }
        Some(chips.into_any_element())
    }

    pub(super) fn zapper_manage(
        &mut self,
        zapper: &Zapper,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Teammates may message a team Zapper; only its owner manages it.
        if !self.state.read(cx).owns_zapper(&zapper.id) {
            return div().into_any_element();
        }
        let mut manage = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(section("Manage", theme));
        for (key, glyph, label, kind) in [
            (
                "zapper-fresh",
                icons::RESTART,
                "Start a fresh conversation",
                0,
            ),
            ("zapper-stop", icons::STOP, "Stop Zapper", 1),
            (
                "zapper-archive",
                icons::ARCHIVE_MINIMALISTIC,
                "Archive Zapper and threads",
                2,
            ),
        ] {
            let z = zapper.clone();
            manage = manage.child(list_row(
                key,
                glyph,
                theme.text_muted,
                label.to_owned(),
                None,
                theme,
                move |this, _, _, cx| {
                    let (action, after) = match kind {
                        0 => (
                            ZapperAction::FreshConversation,
                            ZapperAfter::OpenCoordinator,
                        ),
                        1 => (
                            ZapperAction::SetStatus {
                                status: ZapperStatus::Stopped,
                            },
                            ZapperAfter::LeavePage,
                        ),
                        _ => (
                            ZapperAction::SetStatus {
                                status: ZapperStatus::Archived,
                            },
                            ZapperAfter::LeavePage,
                        ),
                    };
                    this.send_zapper_command(z.id.clone(), Some(z.revision), action, after, cx)
                },
                cx,
            ));
        }
        let z = zapper.clone();
        let cloud = self
            .state
            .read(cx)
            .cloud_zapper_workspaces
            .contains_key(&zapper.id);
        if self.zapper_ui.confirm_delete {
            manage = manage
                .child(muted(
                    if cloud {
                        "Delete this Zapper? Its cloud computer is deleted with it."
                    } else {
                        "Delete this Zapper? Its threads and documents are kept."
                    },
                    theme,
                ))
                .child(list_row(
                    "zapper-delete-confirm",
                    icons::TRASH_BIN_MINIMALISTIC,
                    theme.danger,
                    "Delete Zapper".to_owned(),
                    None,
                    theme,
                    move |this, _, _, cx| {
                        this.zapper_ui.confirm_delete = false;
                        this.send_zapper_command(
                            z.id.clone(),
                            Some(z.revision),
                            ZapperAction::Delete,
                            ZapperAfter::LeavePage,
                            cx,
                        );
                    },
                    cx,
                ));
        } else {
            manage = manage.child(list_row(
                "zapper-delete",
                icons::TRASH_BIN_MINIMALISTIC,
                theme.danger,
                "Delete…".to_owned(),
                None,
                theme,
                |this, _, _, cx| {
                    this.zapper_ui.confirm_delete = true;
                    cx.notify();
                },
                cx,
            ));
        }
        manage.into_any_element()
    }

    fn zapper_threads(
        &mut self,
        zapper: &Zapper,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let workers = self.zapper_thread_list(zapper, true, cx);
        let new_zapper = zapper.clone();
        let mut threads = div().flex().flex_col().gap(px(2.0)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section(format!("Threads · {}", workers.len()), theme))
                .child(action(
                    "zapper-new-worker",
                    "New thread",
                    theme,
                    move |this, _, _, cx| {
                        this.open_zapper_dialog(new_zapper.clone(), Kind::Thread(None), cx)
                    },
                    cx,
                )),
        );
        if workers.is_empty() {
            threads = threads.child(muted(
                "Threads this Zapper starts or adopts appear here.",
                theme,
            ));
        }
        for worker in workers {
            let id = worker.chat_id.clone();
            // The same mark and name the strip above the composer shows.
            let mark = worker.mark;
            let status = mark.label();
            let name = worker.name.clone();
            let open = id.clone();
            let row_group = SharedString::from(format!("zapper-thread-row-{id}"));
            let mut actions = div()
                .absolute()
                .right(px(4.0))
                .top(px(0.0))
                .bottom(px(0.0))
                .flex()
                .items_center()
                .gap(px(1.0))
                .invisible()
                .group_hover(row_group.clone(), |d| d.visible());
            let z = zapper.clone();
            let message = id.clone();
            actions = actions.child(thread_action(
                format!("zapper-message-{id}"),
                icons::CHAT_ROUND_LINE,
                "Send a message",
                theme,
                move |this, _, _, cx| {
                    this.open_zapper_dialog(z.clone(), Kind::Thread(Some(message.clone())), cx)
                },
                cx,
            ));
            for (label, glyph, kind) in [
                ("Stop", icons::STOP, 0),
                ("Release from Zapper", icons::ARROW_UP_RIGHT, 2),
                ("Archive", icons::ARCHIVE_MINIMALISTIC, 1),
            ] {
                let chat_id = id.clone();
                let z = zapper.clone();
                actions = actions.child(thread_action(
                    format!("zapper-worker-{kind}-{id}"),
                    glyph,
                    label,
                    theme,
                    move |this, _, _, cx| {
                        let chat_id = chat_id.clone();
                        if kind == 1 {
                            this.archive_zapper_thread(&z, chat_id, cx);
                            return;
                        }
                        let action = if kind == 0 {
                            ZapperAction::StopWorker { chat_id }
                        } else {
                            ZapperAction::ReleaseWorker { chat_id }
                        };
                        this.send_zapper_command(
                            z.id.clone(),
                            Some(z.revision),
                            action,
                            ZapperAfter::Stay,
                            cx,
                        );
                    },
                    cx,
                ));
            }
            threads = threads.child(
                div()
                    .id(SharedString::from(format!("zapper-open-{id}")))
                    .group(row_group)
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(name.clone()))
                    .relative()
                    .mx(px(-8.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.element_hover))
                    .child(zuse_viewport::zapper_issues::thread_mark_icon(
                        format!("zapper-threads-mark-{id}"),
                        mark,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::typography::ui_rems(13.0))
                                    .text_color(theme.text)
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(crate::typography::ui_rems(11.0))
                                    .text_color(theme.text_faint)
                                    .child(status),
                            ),
                    )
                    .children(self.zapper_worker_usage(zapper, &id, cx).map(|cost| {
                        div()
                            .flex_none()
                            .pr(px(18.))
                            .text_size(px(11.))
                            .text_color(theme.text_muted)
                            .child(cost)
                    }))
                    .child(actions)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let computer = this.zapper_ui.computer.clone();
                        this.open_zapper_chat_on(&computer, open.clone(), cx)
                    })),
            );
        }
        let mut view = div().flex().flex_col().gap(px(14.0)).child(threads);
        if let Some(finished) = self.zapper_finished_threads(zapper, theme, cx) {
            view = view.child(finished);
        }
        // The current conversation is already open beside this panel.
        if zapper.previous_coordinator_chats.is_empty() {
            return view.into_any_element();
        }
        let mut coordinator = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(section("Conversations", theme));
        let current = zapper.coordinator_chat_id.clone();
        coordinator = coordinator.child(list_row(
            "zapper-current-conversation",
            icons::CHAT_ROUND_LINE,
            theme.text_muted,
            "Current conversation".to_owned(),
            None,
            theme,
            move |this, _, _, cx| {
                this.open_chat(current.clone(), cx);
            },
            cx,
        ));
        for (index, id) in zapper.previous_coordinator_chats.iter().enumerate().rev() {
            let id = id.clone();
            coordinator = coordinator.child(list_row(
                format!("zapper-history-{id}"),
                icons::HISTORY,
                theme.text_faint,
                format!("Conversation {}", index + 1),
                None,
                theme,
                move |this, _, _, cx| {
                    this.open_chat(id.clone(), cx);
                },
                cx,
            ));
        }
        view = view.child(coordinator);
        view.into_any_element()
    }

    /// Threads this Zapper started and later released. They stay out of
    /// project lists, so this collapsed group keeps them a click away.
    fn zapper_finished_threads(
        &mut self,
        zapper: &Zapper,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let finished: Vec<String> = finished_zapper_threads(zapper)
            .into_iter()
            .filter(|id| !self.zapper_thread_archived(id, cx))
            .collect();
        if finished.is_empty() {
            return None;
        }
        let open = self.zapper_ui.finished_open;
        let mut group = div().flex().flex_col().gap(px(2.0)).child(
            div()
                .id("zapper-finished-threads")
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!(
                    "Finished threads, {}",
                    if open { "expanded" } else { "collapsed" }
                )))
                .flex()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .child(section(format!("Finished · {}", finished.len()), theme))
                .child(
                    icon(if open {
                        icons::ALT_ARROW_DOWN
                    } else {
                        icons::ALT_ARROW_RIGHT
                    })
                    .size(px(11.0))
                    .mb(px(4.0))
                    .text_color(theme.text_faint),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.zapper_ui.finished_open = !this.zapper_ui.finished_open;
                    cx.notify();
                })),
        );
        if !open {
            return Some(group.into_any_element());
        }
        for id in finished {
            let title = {
                let state = self.zapper_state(cx).read(cx);
                let title = state
                    .chats
                    .iter()
                    .find(|c| c.id == id)
                    .and_then(|c| c.title.as_deref());
                thread_label(zapper, &id, title)
            };
            let code = zapper
                .issues
                .iter()
                .find(|i| i.threads.contains(&id))
                .map(|i| i.code());
            let code = match (code, self.zapper_worker_usage(zapper, &id, cx)) {
                (Some(code), Some(cost)) => Some(format!("{code}  ·  {cost}")),
                (code, cost) => code.or(cost),
            };
            let open = id.clone();
            group = group.child(list_row(
                format!("zapper-finished-{id}"),
                icons::CHAT_ROUND_LINE,
                theme.text_faint,
                title,
                code,
                theme,
                move |this, _, _, cx| this.open_chat(open.clone(), cx),
                cx,
            ));
        }
        Some(group.into_any_element())
    }

    /// The folder new files and folders go in: the selected folder, or the
    /// selected file's folder, as a path prefix.
    fn zapper_tree_prefix(&self) -> String {
        let Some(selected) = &self.zapper_ui.tree_selected else {
            return String::new();
        };
        let folder = match selected.split_once(':') {
            Some(("d", path)) => path,
            Some((_, path)) => path.rsplit_once('/').map_or("", |(parent, _)| parent),
            None => "",
        };
        if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        }
    }

    /// Drive: the Zapper's files and folders as a tree, like the workspace
    /// explorer. Folders toggle, files open in their own tab.
    fn zapper_drive(
        &mut self,
        zapper: &Zapper,
        files: &[ZapperFile],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use zuse_protocol::presentation::zapper_files::{initially_open, reserved_role};
        let loaded = self.zapper_ui.files_zapper.as_deref() == Some(zapper.id.as_str());
        if loaded && self.zapper_ui.tree_zapper.as_deref() != Some(zapper.id.as_str()) {
            self.zapper_ui.tree_zapper = Some(zapper.id.clone());
            self.zapper_ui.tree_open = initially_open(files, &zapper.folders);
            self.zapper_ui.tree_selected = None;
        }
        self.zapper_ui.tree_folders = zapper.folders.clone();
        let focus = self
            .zapper_ui
            .tree_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let rows = drive_rows(files, &zapper.folders, &self.zapper_ui.tree_open);
        let name = zapper.config.name.trim();
        let mut view = div()
            .flex()
            .flex_col()
            .child(section(
                if name.is_empty() {
                    "About".to_owned()
                } else {
                    format!("About {name}")
                },
                theme,
            ))
            .child(
                div()
                    .pt(px(4.))
                    .pb(px(16.))
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(ABOUT_FILES.into_iter().map(|path| {
                        let written =
                            latest_file(files, path).is_some_and(|f| !f.content.trim().is_empty());
                        let role = reserved_role(path).unwrap_or(path);
                        div()
                            .id(SharedString::from(format!("zapper-about-{path}")))
                            .debug_selector(move || format!("zapper-about-{path}"))
                            .role(gpui::Role::Button)
                            .tab_index(0)
                            .aria_label(if written {
                                role.to_owned()
                            } else {
                                format!("{role}, empty")
                            })
                            .tip(if written {
                                path.to_owned()
                            } else {
                                format!("{path} · empty")
                            })
                            .h(px(26.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme
                                .element_hover
                                .opacity(if written { 0.6 } else { 0.25 }))
                            .hover(|d| d.bg(theme.element_hover))
                            .text_size(crate::typography::ui_rems(12.))
                            .text_color(if written {
                                theme.text
                            } else {
                                theme.text_faint
                            })
                            .child(role)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.show_zapper_page(ZapperPage::File(path.into()), cx)
                            }))
                    })),
            )
            .child(section("Files", theme))
            .child(
                div()
                    .id("zapper-files-tree")
                    .role(gpui::Role::Tree)
                    .aria_label("Zapper files")
                    .track_focus(&focus)
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        this.zapper_tree_key(event, cx)
                    }))
                    .mx(px(-8.0))
                    .flex()
                    .flex_col()
                    .children(
                        rows.iter()
                            .map(|row| self.zapper_file_row(zapper, row, files, theme, cx)),
                    ),
            );
        if !loaded && files.is_empty() {
            view = view.child(muted("Loading files…", theme));
        } else if rows.is_empty() {
            view = view.child(
                div()
                    .pt(px(10.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_faint)
                    .child("Keep decisions in decisions/, references in knowledge/ and reusable procedures in skills/."),
            );
        }
        view.into_any_element()
    }

    /// The file tree's keys, like the workspace explorer: Up and Down move
    /// the selection, Right opens a folder or steps into it, Left closes it
    /// or steps out, Enter opens a file or toggles a folder, F2 renames or
    /// moves and Delete deletes, both behind their dialogs.
    fn zapper_tree_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        use zuse_protocol::presentation::zapper_files::{TreeKey, tree_key};
        let Some(zapper) = self.selected_zapper(cx) else {
            return;
        };
        let files = self.zapper_ui.files.clone();
        let rows = drive_rows(&files, &zapper.folders, &self.zapper_ui.tree_open);
        let Some(action) = tree_key(
            &rows,
            self.zapper_ui.tree_selected.as_deref(),
            event.keystroke.key.as_str(),
        ) else {
            return;
        };
        cx.stop_propagation();
        match action {
            TreeKey::Select(key) => self.zapper_ui.tree_selected = Some(key),
            TreeKey::Expand(path) => {
                self.zapper_ui.tree_open.insert(path);
            }
            TreeKey::Collapse(path) => {
                self.zapper_ui.tree_open.remove(&path);
            }
            TreeKey::Open(path) => return self.show_zapper_page(ZapperPage::File(path), cx),
            TreeKey::Move(row) | TreeKey::Delete(row) => {
                let delete = matches!(event.keystroke.key.as_str(), "delete" | "backspace");
                let kind = super::zapper_forms::file_action(&row, &files, &zapper.folders, delete);
                return self.open_zapper_dialog(zapper, kind, cx);
            }
        }
        cx.notify();
    }

    fn zapper_file_row(
        &self,
        zapper: &Zapper,
        row: &zuse_protocol::presentation::zapper_files::FileRow,
        files: &[ZapperFile],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::file_icons::FileIconIdentity;
        use crate::files::tree::{TREE_INDENT, TREE_ROW_HEIGHT, with_indent_guides};
        let key = row.key();
        let selected = self.zapper_ui.tree_selected.as_deref() == Some(key.as_str());
        let path = row.path.clone();
        let folder = row.folder;
        let trailing = |id: &str, glyph: &'static str, tip: &'static str| {
            div()
                .id(SharedString::from(format!("{id}-{}", row.path)))
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!("{tip} {}", row.path)))
                .tip(tip)
                .size(px(20.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .cursor_pointer()
                .hover(|d| d.bg(theme.element_hover))
                .child(icon(glyph).size(px(12.0)).text_color(theme.text_muted))
        };
        let actions = (selected && !row.reserved).then(|| {
            let (move_zapper, delete_zapper) = (zapper.clone(), zapper.clone());
            let (move_kind, delete_kind) = (
                super::zapper_forms::file_action(row, files, &zapper.folders, false),
                super::zapper_forms::file_action(row, files, &zapper.folders, true),
            );
            div()
                .ml_auto()
                .flex()
                .gap(px(2.0))
                .child(
                    trailing("zapper-file-move", icons::PEN, "Rename or move").on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_zapper_dialog(move_zapper.clone(), move_kind.clone(), cx)
                        }),
                    ),
                )
                .child(
                    trailing(
                        "zapper-file-delete",
                        icons::TRASH_BIN_MINIMALISTIC,
                        "Delete",
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_zapper_dialog(delete_zapper.clone(), delete_kind.clone(), cx)
                    })),
                )
        });
        let content = div()
            .id(SharedString::from(format!("zapper-file-row-{key}")))
            .role(gpui::Role::TreeItem)
            .aria_label(SharedString::from(row.path.clone()))
            .aria_selected(selected)
            .when(folder, |d| d.aria_expanded(row.expanded))
            .debug_selector({
                let key = key.clone();
                move || format!("zapper-file:{key}")
            })
            .h(px(TREE_ROW_HEIGHT))
            .w_full()
            .pl(px(8.0 + row.depth as f32 * TREE_INDENT))
            .pr(px(6.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .when(selected, |d| d.bg(crate::theme::wash(0.12)))
            .when(!selected, |d| d.hover(|s| s.bg(crate::theme::wash(0.055))))
            .child(
                div()
                    .size(px(14.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(folder, |d| {
                        d.child(
                            icon(if row.expanded {
                                icons::ALT_ARROW_DOWN
                            } else {
                                icons::ALT_ARROW_RIGHT
                            })
                            .size(px(11.0))
                            .text_color(theme.text_faint),
                        )
                    }),
            )
            .child(if folder {
                icon(if row.expanded {
                    icons::FOLDER_OPEN
                } else {
                    icons::FOLDER
                })
                .size(px(14.0))
                .flex_none()
                .text_color(theme.text_muted)
                .into_any_element()
            } else {
                crate::file_icons::icon(FileIconIdentity::file(&row.name), theme.appearance)
                    .size(px(14.0))
                    .when(row.version.is_none(), |d| d.opacity(0.55))
                    .into_any_element()
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(12.5))
                    .text_color(if selected {
                        theme.text_strong
                    } else if folder && !row.expanded || row.version.is_none() && !folder {
                        theme.text_muted
                    } else {
                        theme.text
                    })
                    .child(row.name.clone()),
            )
            .children(
                zuse_protocol::presentation::zapper_files::reserved_role(&row.path)
                    .filter(|_| !folder && row.depth == 0)
                    .map(|role| {
                        div()
                            .flex_none()
                            .text_size(crate::typography::ui_rems(11.0))
                            .text_color(theme.text_faint)
                            .child(if row.version.is_none() {
                                format!("{role} · not written")
                            } else {
                                role.to_owned()
                            })
                    }),
            )
            .when(row.conflict, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(crate::typography::ui_rems(11.0))
                        .text_color(theme.warning)
                        .child("conflicts with folder"),
                )
            })
            .children(actions)
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(focus) = &this.zapper_ui.tree_focus {
                    focus.focus(window, cx);
                }
                this.zapper_ui.tree_selected = Some(key.clone());
                if folder {
                    if !this.zapper_ui.tree_open.remove(&path) {
                        this.zapper_ui.tree_open.insert(path.clone());
                    }
                    cx.notify();
                } else {
                    this.show_zapper_page(ZapperPage::File(path.clone()), cx);
                }
            }))
            .into_any_element();
        with_indent_guides(content, row.depth, TREE_ROW_HEIGHT, theme)
    }

    /// A Drive document in its own tab, rendered as markdown. Edit opens the
    /// document editor.
    fn zapper_document(
        &mut self,
        zapper: &Zapper,
        path: &str,
        files: &[ZapperFile],
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use zuse_protocol::presentation::zapper_files::{reserved_about, reserved_role};
        let about = reserved_about(path).map(|about| muted(about, theme));
        let Some(file) = latest_file(files, path).cloned() else {
            if self.zapper_ui.loading || self.zapper_history_view() {
                return muted("Loading document…", theme).into_any_element();
            }
            let Some(about) = about else {
                return muted("This file was moved or deleted.", theme).into_any_element();
            };
            // A reserved file an older Zapper never wrote: write it here.
            let (z, path) = (zapper.clone(), path.to_owned());
            return div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(about)
                .child(muted("Not written yet.", theme))
                .child(action(
                    "zapper-document-write",
                    "Write",
                    theme,
                    move |this, _, _, cx| {
                        let file = ZapperFile {
                            item_id: None,
                            path: path.clone(),
                            ..Default::default()
                        };
                        this.open_zapper_dialog(z.clone(), Kind::File(file), cx)
                    },
                    cx,
                ))
                .into_any_element();
        };
        const MAX_ZAPPER_DOCUMENTS: usize = 64;
        self.zapper_ui.documents_tick = self.zapper_ui.documents_tick.wrapping_add(1);
        let tick = self.zapper_ui.documents_tick;
        let tree = match self.zapper_ui.documents.get_mut(path) {
            Some((version, last_used, tree)) if *version == file.version => {
                *last_used = tick;
                tree.clone()
            }
            _ => {
                let tree = std::sync::Arc::new(crate::markdown::parse_full(&file.content));
                if !self.zapper_ui.documents.contains_key(path)
                    && self.zapper_ui.documents.len() >= MAX_ZAPPER_DOCUMENTS
                {
                    if let Some(oldest) = self
                        .zapper_ui
                        .documents
                        .iter()
                        .min_by_key(|(_, (_, last_used, _))| *last_used)
                        .map(|(k, _)| k.clone())
                    {
                        self.zapper_ui.documents.remove(&oldest);
                    }
                }
                self.zapper_ui
                    .documents
                    .insert(path.to_owned(), (file.version, tick, tree.clone()));
                tree
            }
        };
        let options = crate::markdown::render::RenderOptions::settled(
            format!("zapper-document-{path}").into(),
        );
        let z = zapper.clone();
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                icon(icons::DOCUMENT)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(13.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child(file.path.clone()),
            )
            .children(reserved_role(path).map(|role| {
                div()
                    .flex_none()
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(theme.text_muted)
                    .child(role)
            }))
            .child(
                div()
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(theme.text_faint)
                    .child(format!("v{}", file.version)),
            )
            .child(action(
                "zapper-document-edit",
                "Edit",
                theme,
                move |this, _, _, cx| {
                    this.open_zapper_dialog(z.clone(), Kind::File(file.clone()), cx)
                },
                cx,
            ));
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(header)
            .children(about)
            .child(
                div()
                    .min_w_0()
                    .text_size(crate::typography::ui_rems(13.0))
                    .child(crate::markdown::render::render_tree(
                        &tree,
                        &options,
                        theme,
                        window,
                        &|_| None,
                    )),
            )
            .into_any_element()
    }

    fn zapper_history(
        &mut self,
        zapper: &Zapper,
        files: Vec<ZapperFile>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let latest = files.iter().fold(
            std::collections::HashMap::<String, u32>::new(),
            |mut versions, file| {
                versions
                    .entry(file.path.clone())
                    .and_modify(|v| *v = (*v).max(file.version))
                    .or_insert(file.version);
                versions
            },
        );
        let mut view = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(section("Document versions", theme));
        if files.is_empty() {
            view = view.child(muted(
                if self.zapper_ui.loading {
                    "Loading history…"
                } else {
                    "No versions yet."
                },
                theme,
            ));
        }
        let mut files = files;
        files.sort_by(|a, b| a.path.cmp(&b.path).then(b.version.cmp(&a.version)));
        for file in files {
            let current = *latest.get(&file.path).unwrap_or(&file.version);
            let z = zapper.clone();
            view = view.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(6.0))
                    .py(px(5.0))
                    .child(
                        icon(icons::DOCUMENT)
                            .size(px(13.0))
                            .text_color(theme.text_faint),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::ui_rems(12.5))
                            .text_color(theme.text)
                            .child(file.path.clone()),
                    )
                    .child(
                        div()
                            .text_size(crate::typography::ui_rems(11.0))
                            .text_color(theme.text_faint)
                            .child(if current == file.version {
                                format!("v{} · current", file.version)
                            } else {
                                format!("v{}", file.version)
                            }),
                    )
                    .when(current > file.version, |d| {
                        d.child(action(
                            format!("zapper-restore-{}-{}", file.path, file.version),
                            "Restore",
                            theme,
                            move |this, _, _, cx| {
                                this.send_zapper_command(
                                    z.id.clone(),
                                    Some(z.revision),
                                    ZapperAction::RestoreFile {
                                        path: file.path.clone(),
                                        version: file.version,
                                        expected_version: current,
                                    },
                                    ZapperAfter::Stay,
                                    cx,
                                )
                            },
                            cx,
                        ))
                    }),
            );
        }
        view.into_any_element()
    }
}

/// Native visual QA of the Zapper panel with seeded documents.
#[cfg(feature = "appshots-fixture")]
impl Shell {
    /// Focuses Drive's tree, so key presses the window receives reach it.
    pub fn fixture_zapper_tree_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.zapper_ui.tree_focus.clone() {
            focus.focus(window, cx);
        }
    }

    /// Keep a seeded pull request tab offline once its page exists.
    /// A `-menu` step also opens Merge's menu.
    pub fn fixture_zapper_settle(&mut self, step: &str, cx: &mut Context<Self>) {
        if let Some((_, page)) = &self.zapper_ui.pull_request_page {
            let menu = step.ends_with("-menu");
            page.update(cx, |page, cx| page.fixture_offline(menu, cx));
        }
        cx.notify();
    }

    pub fn fixture_zapper_panel(
        &mut self,
        files: Vec<ZapperFile>,
        step: &str,
        cx: &mut Context<Self>,
    ) {
        if step == "experimental" {
            self.open_settings(SettingsSection::Experimental, cx);
            return;
        }
        let Some(zapper) = self.selected_zapper(cx) else {
            return;
        };
        self.zapper_ui.files = files;
        self.zapper_ui.files_zapper = Some(zapper.id.clone());
        self.zapper_ui.loaded =
            Some((zapper.id.clone(), zapper.revision, zapper.activity_revision));
        self.zapper_ui.dialog = None;
        self.close_zapper_overflow(cx);
        let issue = zapper
            .issues
            .first()
            .map(|i| ZapperPage::Issue(i.id.clone()));
        let file = self
            .zapper_ui
            .files
            .iter()
            .find(|f| is_document(f))
            .map(|f| ZapperPage::File(f.path.clone()));
        // Coordinator events: the card must not list them.
        self.zapper_ui.events = [
            (
                "e1",
                "thread",
                "Worker was interrupted: rebuild the base image",
            ),
            ("e2", "issueChanged", "ZAP-9 Linked pull request #280"),
            ("e3", "thread", "ZAP-8 Thread report: tests pass"),
        ]
        .into_iter()
        .map(|(id, kind, summary)| ZapperEvent {
            id: id.into(),
            zapper_id: zapper.id.clone(),
            worker_chat_id: if kind == "issueChanged" {
                String::new()
            } else {
                "zapper-worker-1".into()
            },
            kind: kind.into(),
            summary: summary.into(),
            acknowledged: false,
        })
        .collect();
        self.zapper_ui.panel_chat = Some(zapper.coordinator_chat_id.clone());
        match step {
            "chat" | "working" | "question" | "approval" => self.zapper_ui.panel_chat = None,
            "overview" => self.show_zapper_page(ZapperPage::Section(ZapperTab::Overview), cx),
            // The Overview with Open issues and Drive folded to their headers.
            "overview-folded" => {
                self.show_zapper_page(ZapperPage::Section(ZapperTab::Overview), cx);
                if let Some(panel) = self.zapper_ui.issues.clone() {
                    panel.update(cx, |p, cx| {
                        for title in ["Open issues", "Drive"] {
                            if !p.overview_collapsed(title) {
                                p.toggle_overview_section(title, cx);
                            }
                        }
                    });
                }
            }
            "issue" => {
                self.show_zapper_page(ZapperPage::Section(ZapperTab::Issues), cx);
                if let Some(page) = issue {
                    self.show_zapper_page(page, cx);
                }
            }
            // `issue-events`, `issue-error`: the first issue with its folded
            // events or a failed write shown.
            step if step.starts_with("issue-") => {
                self.show_zapper_page(ZapperPage::Section(ZapperTab::Issues), cx);
                let first = zapper.issues.first().map(|i| i.id.clone());
                if let Some(page) = issue {
                    self.show_zapper_page(page, cx);
                }
                if let Some(panel) = self.zapper_ui.issues.clone() {
                    panel.update(cx, |p, cx| {
                        if let Some(id) = first {
                            p.show_issue(id, cx);
                        }
                        p.fixture_show(&step["issue-".len()..], cx)
                    });
                }
            }
            "drive" => self.show_zapper_page(ZapperPage::Section(ZapperTab::Drive), cx),
            // `drive-nested`, `drive-delete`, `drive-move`, `drive-folder`,
            // `drive-empty`: the file tree opened, with a dialog for the action.
            step if step.starts_with("drive-") => {
                use zuse_protocol::{
                    presentation::zapper_files::tree_rows, zappers::RESERVED_FILES,
                };
                if step == "drive-empty" {
                    self.zapper_ui
                        .files
                        .retain(|f| RESERVED_FILES.contains(&f.path.as_str()));
                    self.zapper_state(cx).update(cx, |state, _| {
                        if let Some(z) = state.zappers.iter_mut().find(|z| z.id == zapper.id) {
                            z.folders.clear();
                        }
                    });
                }
                let folders = if step == "drive-empty" {
                    vec![]
                } else {
                    zapper.folders.clone()
                };
                self.zapper_ui.tree_zapper = Some(zapper.id.clone());
                self.zapper_ui.tree_open = ["handoffs", "handoffs/design-references", "reports"]
                    .map(String::from)
                    .into();
                self.zapper_ui.tree_selected = Some("f:NOTES.md".into());
                self.show_zapper_page(ZapperPage::Section(ZapperTab::Drive), cx);
                let files = self.zapper_ui.files.clone();
                let row = |path: &str| {
                    tree_rows(&files, &folders, &self.zapper_ui.tree_open)
                        .into_iter()
                        .find(|r| r.path == path)
                };
                if step == "drive-keyboard" {
                    self.zapper_ui.tree_selected =
                        Some("f:handoffs/design-references/sidebar.md".into());
                }
                if step == "drive-conflict" {
                    // What an older engine leaves: a file over a folder.
                    self.zapper_ui.files.push(ZapperFile {
                        item_id: None,
                        path: "handoffs".into(),
                        version: 1,
                        content: "Written by an older engine".into(),
                        deleted: false,
                    });
                    self.zapper_ui.tree_selected = Some("f:handoffs".into());
                }
                let kind = match step {
                    "drive-delete" => row("handoffs")
                        .map(|r| super::zapper_forms::file_action(&r, &files, &folders, true)),
                    "drive-move" => row("reports")
                        .map(|r| super::zapper_forms::file_action(&r, &files, &folders, false)),
                    "drive-folder" => Some(Kind::Folder("handoffs/".into())),
                    _ => None,
                };
                if let Some(kind) = kind {
                    self.open_zapper_dialog(zapper.clone(), kind, cx);
                }
            }
            "file" => {
                if let Some(page) = file {
                    self.show_zapper_page(page, cx);
                }
            }
            // `pr-ready`, `pr-blocked`, `pr-draft`: the PR tab on seeded,
            // offline details linked from the second issue.
            step if step.starts_with("pr-") => {
                let url = "https://github.com/zuse-fixture/zapper/pull/42".to_owned();
                crate::pull_request_detail::fixture_seed_zapper_pull_request(
                    &self.pull_request_cache,
                    Some(zapper.config.home_device_id.clone()),
                    &url,
                    step["pr-".len()..].trim_end_matches("-menu"),
                );
                self.zapper_ui.pull_request_page = None;
                self.zapper_ui.pull_request_subscription = None;
                let link = ZapperIssuePullRequest {
                    url: url.clone(),
                    title: "Zapper panel: closable tabs".into(),
                };
                self.zapper_state(cx).update(cx, |state, _| {
                    if let Some(issue) = state
                        .zappers
                        .iter_mut()
                        .find(|z| z.id == zapper.id)
                        .and_then(|z| z.issues.get_mut(1))
                    {
                        issue.pull_requests = vec![link];
                    }
                });
                self.show_zapper_page(ZapperPage::PullRequest(url), cx);
            }
            "threads" => {
                self.zapper_ui.finished_open = true;
                self.show_zapper_page(ZapperPage::Section(ZapperTab::Threads), cx);
            }
            "history-menu" => self.zapper_ui.overflow.open(()),
            "history" => self.show_zapper_page(ZapperPage::History, cx),
            "close" => {
                let active = self.zapper_ui.tabs.active().clone();
                self.close_zapper_page(&active, cx);
            }
            _ => self.show_zapper_page(ZapperPage::Section(ZapperTab::Overview), cx),
        }
        // Page changes ask for a reload; the seeded files stand in for it.
        self.zapper_ui.loaded =
            Some((zapper.id.clone(), zapper.revision, zapper.activity_revision));
        cx.notify();
    }
}

/// A Zapper thread's phase and what it awaits, on the computer whose state is
/// `state`.
fn zapper_thread_phase_in(
    state: &AppState,
    chat: &str,
) -> (ThreadPhase, Option<zuse_protocol::AwaitingInputKind>) {
    let Some(row) = state.chats.iter().find(|c| c.id == chat) else {
        return (ThreadPhase::NotStarted, None);
    };
    let status = state.display_status_for(row, chrono::Utc::now());
    let awaiting = state.session_for(chat).and_then(|s| s.awaiting_input);
    (
        thread_phase(status, row.last_message_at.is_some()),
        awaiting,
    )
}

/// A local Zapper thread's mark: its chat's state on its computer.
pub(super) fn local_thread_mark(state: &AppState, chat: &str) -> ThreadPhase {
    zapper_thread_phase_in(state, chat).0
}

/// Resolve a logical worker chat only after its executing computer is known.
fn cloud_zapper_session(
    workspace: &str,
    chat: &str,
    worker: bool,
    threads: Option<&std::collections::BTreeMap<String, ZapperCloudThread>>,
) -> Option<(String, String)> {
    let (workspace, session) = if worker {
        let thread = threads?.get(chat)?;
        (thread.workspace_id.as_str(), thread.session_id.as_str())
    } else {
        (workspace, chat)
    };
    // An unnamed conversation would read the computer's first chat
    // session, which is never the Zapper's, and the view would close
    // itself as "no longer have access".
    (!workspace.is_empty() && !session.is_empty())
        .then(|| (workspace.to_owned(), session.to_owned()))
}

#[test]
fn cloud_workers_open_their_own_session_without_falling_back_to_the_coordinator() {
    let threads = std::collections::BTreeMap::from([(
        "logical-worker".to_owned(),
        ZapperCloudThread {
            workspace_id: "worker-computer".into(),
            session_id: "actual-session".into(),
        },
    )]);
    assert_eq!(
        cloud_zapper_session("coordinator-computer", "coordinator", false, None),
        Some(("coordinator-computer".into(), "coordinator".into()))
    );
    assert_eq!(
        cloud_zapper_session(
            "coordinator-computer",
            "logical-worker",
            true,
            Some(&threads)
        ),
        Some(("worker-computer".into(), "actual-session".into()))
    );
    assert_eq!(
        cloud_zapper_session(
            "coordinator-computer",
            "pending-worker",
            true,
            Some(&threads)
        ),
        None
    );
    assert_eq!(
        cloud_zapper_session("coordinator-computer", "logical-worker", true, None),
        None
    );
    assert_eq!(
        cloud_zapper_session("coordinator-computer", "", false, None),
        None
    );
}

#[test]
fn a_new_cloud_zapper_opens_the_conversation_its_computer_creates() {
    // Its computer listed it but has not published it yet: the sidebar row
    // comes from the launch, and opening it must name the coordinator the
    // computer's engine creates, not the computer's first chat session.
    let launch = serde_json::json!({"zapperId": "seo", "commandId": "zapper-launch-seo",
        "action": {"type": "create", "config": {"name": "seo agent", "purpose": "",
            "homeDeviceId": "", "workerDeviceId": "", "repositories": [],
            "coordinatorModel": {"harness": "claude-code", "model": "claude-sonnet-5"},
            "maxConcurrentWorkers": 4, "maxFollowups": 3}}});
    let placeholder = zuse_protocol::zappers::launch_placeholder(&launch).unwrap();
    assert_eq!(
        cloud_zapper_session(
            "zapper-computer",
            &placeholder.coordinator_chat_id,
            false,
            None
        ),
        Some(("zapper-computer".into(), "zapper-seo-0".into()))
    );
}

impl Shell {
    /// Run a Zapper action on the computer `key` keeps its Zappers on: the
    /// Zapper pages, dialogs and commands act on that computer from here on.
    fn on_zapper_computer(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Shell, &mut Context<Shell>) + 'static,
    ) {
        if let Some(key) = self.computers.canonical_key(key) {
            self.zapper_ui.computer = key;
            action(self, cx);
        }
    }

    /// Cloud conversations retain their saved history and wake through the cloud queue.
    pub(super) fn open_cloud_zapper_chat(&mut self, chat: &str, cx: &mut Context<Self>) -> bool {
        let (target, label, zapper) = match self.cloud_zapper_chat_target(chat, cx) {
            CloudZapperChat::NotCloud => return false,
            CloudZapperChat::Starting => {
                self.show_notice(crate::toast::ToastKind::Info, "Thread is starting…", cx);
                return true;
            }
            CloudZapperChat::On {
                target,
                label,
                zapper,
            } => (target, label, zapper),
        };
        let session = target.initial_session.clone();
        // The cloud computer is one more computer: its Zapper chat opens in
        // the same views, on the same engine calls, as this computer's.
        let key = self.cloud_zapper_computer(target, label, zapper, cx);
        if !self.front_computer(&key, cx) {
            return false;
        }
        self.set_route(Route::Chat, cx);
        self.with_chat(cx, |surface, cx| surface.open_chat(session, cx));
        true
    }

    /// A Zapper's working thread, opened beside its coordinator's chat the
    /// way a subagent opens (`ChatSurface::add_subagent_surface_in`), never
    /// as a page of its own. A local Zapper's thread is a chat on its
    /// computer; a cloud Zapper's runs on its own cloud computer, read
    /// through that computer's state, whose saved history shows while it
    /// is asleep or not connected (`AppState::read_saved_history`).
    pub(super) fn open_zapper_thread_beside(
        &mut self,
        thread: &str,
        title: String,
        cx: &mut Context<Self>,
    ) {
        let conversation = self.chat_surface.read(cx).conversation_state(cx);
        let Some(coordinator) = conversation.read(cx).selected_chat.clone() else {
            return;
        };
        let (state, doc) = match self.cloud_zapper_chat_target(thread, cx) {
            CloudZapperChat::NotCloud => (conversation, thread.to_owned()),
            CloudZapperChat::Starting => {
                self.show_notice(crate::toast::ToastKind::Info, "Thread is starting…", cx);
                return;
            }
            CloudZapperChat::On {
                target,
                label,
                zapper,
            } => {
                let session = target.initial_session.clone();
                let key = self.cloud_zapper_computer(target, label, zapper, cx);
                let Some(state) = self.computers.client_of(&key) else {
                    return;
                };
                (state, session)
            }
        };
        self.with_chat(cx, |surface, cx| {
            surface.add_subagent_surface_in(state.clone(), coordinator, doc, title, false, cx)
        });
        // Its computer asleep (or never connected here), the thread shows
        // what it saved.
        AppState::show_saved_history_if_wanted(state, cx);
    }

    /// Where a cloud Zapper's chat (its coordinator or a thread) runs.
    fn cloud_zapper_chat_target(&self, chat: &str, cx: &App) -> CloudZapperChat {
        let state = self.state.read(cx);

        let Some(zapper) = state.zappers.iter().find(|z| {
            z.coordinator_chat_id == chat
                || z.previous_coordinator_chats.iter().any(|id| id == chat)
                || z.workers.iter().any(|worker| worker.chat_id == chat)
        }) else {
            return CloudZapperChat::NotCloud;
        };
        let Some(workspace) = state.cloud_zapper_workspaces.get(&zapper.id).cloned() else {
            return CloudZapperChat::NotCloud;
        };
        let Some(subject) = state.cloud_user_id().map(str::to_owned) else {
            return CloudZapperChat::NotCloud;
        };
        let organization = state.cloud_organization_id().map(str::to_owned);
        let Some(controller) = crate::computers::local_engine(cx) else {
            return CloudZapperChat::NotCloud;
        };
        let threads = state
            .cloud_zapper_snapshots
            .get(&zapper.id)
            .map(|s| &s.threads);
        let worker = zapper.workers.iter().any(|worker| worker.chat_id == chat);
        // A thread's computer is known from the Zapper's snapshot, else from
        // the account's list, whose row carries the thread's Zapper link.
        let listed = worker
            .then(|| {
                state
                    .cloud_zapper_thread_rows(&zapper.id, cx)
                    .into_iter()
                    .find(|(owner, _)| owner.thread_id == chat)
            })
            .flatten()
            .and_then(|(_, row)| {
                Some((
                    row["workspaceId"].as_str()?.to_owned(),
                    row["initialSessionId"].as_str()?.to_owned(),
                ))
            });
        let Some((workspace, session)) =
            cloud_zapper_session(&workspace, chat, worker, threads).or(listed)
        else {
            return CloudZapperChat::Starting;
        };
        let label = zapper.config.name.clone();
        // On a thread's computer the Zapper names that thread by its
        // session there.
        let zapper = state
            .cloud_zapper_for_session(
                &workspace,
                &session,
                state.cloud_sidebar_workspace(&workspace, cx),
            )
            .unwrap_or_else(|| zapper.clone());
        CloudZapperChat::On {
            target: crate::state::CloudTarget {
                controller,
                subject,
                organization,
                workspace,
                initial_session: session,
            },
            label,
            zapper,
        }
    }

    /// The chat saved in front was a cloud Zapper's, on its computer: once
    /// the account lists that Zapper again, open it the way it was opened,
    /// through its computer. Like any computer's saved front chat (see
    /// `restore_front_chat`): only once, and only while nothing else was
    /// opened meanwhile.
    pub(super) fn restore_cloud_zapper_front(&mut self, cx: &mut Context<Self>) {
        let Some(front) = self.computers.saved.front.clone() else {
            return;
        };
        let Some(workspace) = front.computer.strip_prefix(crate::computers::CLOUD_PREFIX) else {
            return;
        };
        if self.front_chat(cx).is_some() || self.chat(cx).front.cloud().is_some() {
            return;
        }
        let state = self.state.read(cx);
        if state.cloud_user_id().is_none() {
            return;
        }
        // The Zapper's own computer holds its coordinator; a thread's
        // computer holds the thread, named by its session there.
        let chat = state.zappers.iter().find_map(|zapper| {
            let home = state.cloud_zapper_workspaces.get(&zapper.id)?;
            if home == workspace
                && (zapper.coordinator_chat_id == front.chat
                    || zapper.previous_coordinator_chats.contains(&front.chat))
            {
                return Some(front.chat.clone());
            }
            state
                .cloud_zapper_snapshots
                .get(&zapper.id)?
                .threads
                .iter()
                .find(|(_, thread)| {
                    thread.workspace_id == workspace && thread.session_id == front.chat
                })
                .map(|(logical, _)| logical.clone())
        });
        let Some(chat) = chat else {
            return;
        };
        self.computers.saved.front = None;
        self.open_cloud_zapper_chat(&chat, cx);
    }

    /// The cloud computer `target` names, as another computer in
    /// [`crate::computers::Computers`], connected through its relayed engine
    /// the first time. It knows `zapper` from the start, so the Zapper's
    /// chat reads as its while the computer is still starting. Returns its
    /// key.
    pub(super) fn cloud_zapper_computer(
        &mut self,
        target: crate::state::CloudTarget,
        label: String,
        zapper: Zapper,
        cx: &mut Context<Self>,
    ) -> String {
        let key = crate::computers::cloud_key(&target.workspace);
        // Computers whose Zapper went (deleted, or another account's) go too.
        let live: std::collections::HashSet<String> = self
            .state
            .read(cx)
            .cloud_zapper_workspaces
            .values()
            .chain(
                self.state
                    .read(cx)
                    .cloud_zapper_snapshots
                    .values()
                    .flat_map(|snapshot| snapshot.threads.values())
                    .map(|thread| &thread.workspace_id),
            )
            .map(|workspace| crate::computers::cloud_key(workspace))
            .collect();
        self.computers
            .retain_cloud(|known| known == key || live.contains(known));
        if let Some(client) = self.computers.client_of(&key) {
            client.update(cx, |state, cx| {
                if !state.zappers.iter().any(|z| z.id == zapper.id) {
                    state.zappers.push(zapper);
                    cx.notify();
                }
            });
            return key;
        }
        let mut boot = self.boot.clone();
        // Like a cloud window's: drafts and tabs belong to this account's
        // computer, and the directory never hosts an engine or credentials.
        use sha2::{Digest, Sha256};
        let scope = Sha256::digest(format!("{}\0{}", target.subject, target.workspace).as_bytes());
        boot.data_dir = boot.data_dir.join("cloud-ui").join(format!("{scope:x}"));
        boot.target = Some(crate::state::RemoteTarget::Cloud(target));
        let state = cx.new(|cx| {
            let mut state = AppState::new();
            state.sidebar_only = true;
            state.hosted_on_cloud_computer = true;
            state.computer_label = Some(label.clone());
            state.zappers = vec![zapper];
            state.watch_clock_transitions(cx);
            state
        });
        AppState::bootstrap(state.clone(), boot, cx);
        // Asleep or out of reach, its chat in front shows its saved history
        // (one loader: `AppState::read_saved_history`), from a fresh start
        // too, when no local copy exists.
        cx.observe(&state, |_, state, cx| {
            AppState::show_saved_history_if_wanted(state, cx)
        })
        .detach();
        let remote = crate::computers::RemoteComputer::new(
            key.clone(),
            label,
            crate::computers::Recipe::Unsaved,
            state,
            cx,
        );
        self.computers.add_cloud(remote);
        key
    }

    /// The account's events named cloud computers this app opened (a
    /// Zapper's, a thread's): each one's state reads what changed (see
    /// [`AppState::cloud_computer_changed`]). This computer's one account
    /// feed serves them all; none opens its own.
    pub(super) fn cloud_computers_changed(
        &mut self,
        changed: &crate::state::CloudComputersChanged,
        cx: &mut Context<Self>,
    ) {
        let states: Vec<Entity<AppState>> = match changed {
            crate::state::CloudComputersChanged::All => {
                self.computers.cloud_clients().cloned().collect()
            }
            crate::state::CloudComputersChanged::Named(workspaces) => workspaces
                .iter()
                .filter_map(|workspace| {
                    self.computers
                        .client_of(&crate::computers::cloud_key(workspace))
                })
                .collect(),
        };
        for state in states {
            AppState::cloud_computer_changed(state, cx);
        }
    }

    /// Open a Zapper's chat (its coordinator or a thread) on its computer,
    /// bringing that computer to the front.
    pub(super) fn open_zapper_chat_on(
        &mut self,
        key: &str,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.open_cloud_zapper_chat(&chat_id, cx) {
            return;
        }
        if self.front_computer(key, cx) {
            self.open_chat(chat_id, cx);
        }
    }
}

/// Where a cloud Zapper's chat runs ([`Shell::cloud_zapper_chat_target`]).
enum CloudZapperChat {
    /// Not a cloud Zapper's chat (or this computer is not signed in).
    NotCloud,
    /// A thread delegated whose computer is not listed yet.
    Starting,
    /// On this cloud computer, as its Zapper.
    On {
        target: crate::state::CloudTarget,
        label: String,
        zapper: Zapper,
    },
}

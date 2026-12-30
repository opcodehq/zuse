//! Intern creation is a route-backed dialog. Settings stay in the inspector.
use super::intern_avatar::InternFace;
use super::interns::{intern_avatar, intern_mascot};
use super::*;
use crate::settings::plugins::catalog_ui;
use crate::settings::widgets::{self, ActionTone};
use zuse_protocol::interns::*;
use zuse_protocol::presentation::intern_files::folder_confirmation;
use zuse_protocol::presentation::intern_mascots;
use zuse_protocol::presentation::intern_templates;
use zuse_viewport::onboarding::look;

#[derive(Clone)]
pub(super) enum Kind {
    Config,
    File(InternFile),
    /// A new folder; the path the field starts with.
    Folder(String),
    /// Rename or move a file or folder; `files` is everything under a folder
    /// at the version Drive showed.
    Move {
        path: String,
        folder: bool,
        version: u32,
        files: Vec<InternFileVersion>,
    },
    /// Confirm deleting a file or folder, naming everything it removes.
    Delete {
        path: String,
        folder: bool,
        version: u32,
        files: Vec<InternFileVersion>,
        folders: Vec<String>,
    },
    Thread(Option<String>),
    Decision(InternDecision),
}

/// The move or delete dialog for a file at `version`, or a folder without
/// one, with what it acts on as shown.
pub(super) fn file_action(
    path: &str,
    version: Option<u32>,
    files: &[InternFile],
    folders: &[String],
    delete: bool,
) -> Kind {
    use zuse_protocol::presentation::intern_files::{files_under, folders_under};
    let (path, folder, version) = (path.to_owned(), version.is_none(), version.unwrap_or(0));
    let inner = if folder {
        files_under(files, &path)
    } else {
        vec![]
    };
    if delete {
        Kind::Delete {
            folders: if folder {
                folders_under(folders, &path)
            } else {
                vec![]
            },
            path,
            folder,
            version,
            files: inner,
        }
    } else {
        Kind::Move {
            path,
            folder,
            version,
            files: inner,
        }
    }
}

/// The parts of the form that fold away; opening one closes the others.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Character,
    Advanced,
}

/// The New Intern dropdowns.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FormMenu {
    Machine,
    Projects,
}

/// What a row of a single-choice New Intern dropdown stands for.
#[derive(Clone)]
enum Pick {
    Cloud,
    /// A computer Zuse is connected to: its key and device id.
    Computer(String, String),
    /// A device this computer's engine knows.
    Device(String),
    CloudProject(serde_json::Value),
}

struct PickRow {
    id: String,
    glyph: &'static str,
    label: String,
    active: bool,
    enabled: bool,
    pick: Pick,
}

pub(super) struct Form {
    pub(super) id: String,
    intern: Option<Intern>,
    kind: Kind,
    inputs: Vec<Entity<ComposerInput>>,
    repositories: Vec<InternRepository>,
    /// The project a new thread starts in, when the Intern has several.
    space: Option<String>,
    home: String,
    cloud: bool,
    cloud_project: Option<serde_json::Value>,
    worker_device: String,
    /// The model picked for a new Intern where it runs now; `None` follows
    /// the default.
    model: Option<InternModel>,
    /// New Intern's Model field, and whether it lists Cloud's models.
    model_picker: Option<(bool, Entity<crate::pickers::Pickers>, Subscription)>,
    avatar: InternAvatar,
    /// The user's own picture as a `data:` URL; shown instead of `avatar`.
    pub(super) image: Option<String>,
    /// Projects that existed when "Add" was pressed; a new one is switched on.
    known_spaces: Option<Vec<String>>,
    /// Filters the repository list on New Intern and the Intern editor.
    repo_search: Option<Entity<ComposerInput>>,
    /// Keyboard highlight in the filtered repository list.
    repo_active: Option<usize>,
    repo_scroll: gpui::ScrollHandle,
    page_scroll: gpui::ScrollHandle,
    /// The one part of the form that is unfolded.
    open: Option<Section>,
    max_workers: u32,
    max_followups: u32,
    weekly_review: bool,
    auto_memory: bool,
    collaborators: Vec<String>,
    /// The starter template currently applied to a New Intern draft, if any.
    template_id: Option<&'static str>,
    /// Why Create was refused, until it is pressed again.
    refused: Option<SharedString>,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl Form {
    fn target(&self) -> Option<String> {
        self.intern.as_ref().map(|z| z.id.clone())
    }
}

/// What a successful command does to the surface that sent it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InternAfter {
    Stay,
    CloseDialog,
    /// The page's history entry becomes the new coordinator, so Back skips
    /// the finished form.
    Created,
    LeavePage,
    OpenCoordinator,
}

#[derive(Clone, Copy)]
enum Lines {
    Single,
    /// Long text where Enter starts a new line.
    Prose,
    /// A short message where Enter sends.
    Message,
}

fn fields(kind: &Kind, intern: Option<&Intern>) -> Vec<(&'static str, String, Lines)> {
    match kind {
        Kind::Config => vec![
            (
                if intern.is_some() {
                    "Name"
                } else {
                    "Name your Intern"
                },
                intern.map(|z| z.config.name.clone()).unwrap_or_default(),
                Lines::Single,
            ),
            (
                if intern.is_some() {
                    PURPOSE_HINT
                } else {
                    "What should it take care of? You can also tell it later in chat."
                },
                intern.map(|z| z.config.purpose.clone()).unwrap_or_default(),
                Lines::Prose,
            ),
        ],
        Kind::File(file) if file.version == 0 => vec![
            ("Path", file.path.clone(), Lines::Single),
            ("Content", file.content.clone(), Lines::Prose),
        ],
        Kind::File(file) => vec![("Content", file.content.clone(), Lines::Prose)],
        Kind::Folder(path) => vec![("Path", path.clone(), Lines::Single)],
        Kind::Move { path, .. } => vec![("New path", path.clone(), Lines::Single)],
        Kind::Delete { .. } => vec![],
        Kind::Decision(_) => vec![("Your answer", String::new(), Lines::Message)],
        Kind::Thread(Some(_)) => vec![("Message", String::new(), Lines::Message)],
        Kind::Thread(None) => vec![
            ("What should this thread do?", String::new(), Lines::Message),
            ("HEAD", String::new(), Lines::Single),
        ],
    }
}

/// A text box whose whole frame focuses its input, not just the first line.
fn text_box(input: Entity<ComposerInput>, min_height: f32, cx: &App) -> gpui::Div {
    let focus = input.focus_handle(cx);
    popover::dialog_field(input.into_any_element())
        .min_h(px(min_height))
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            let focus = focus.clone();
            // The input blurs on presses outside its own line box.
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        })
}

/// New Intern lays out in two columns, in one where the window is narrow.
const TWO_COLUMNS: Pixels = px(720.0);

fn intern_dialog_width(viewport: Pixels) -> Pixels {
    let room = viewport - px(32.0);
    if room >= TWO_COLUMNS {
        room.min(px(860.0))
    } else {
        room.min(px(480.0))
    }
}

/// Space between a field's label and its control, everywhere on the form.
const LABEL_GAP: f32 = 8.0;
const PURPOSE_HINT: &str = "Leave blank and it will ask you after it starts.";
/// Compact one-line repository rows; the list shows about seven before it
/// scrolls, the last one cut in half as a hint.
const REPO_ROW_HEIGHT: f32 = 30.0;
const REPO_LIST_HEIGHT: f32 = 4.0 + 7.5 * (REPO_ROW_HEIGHT + 1.0);
/// A New Intern dropdown row, and the list height that shows about seven.
const MENU_ROW_HEIGHT: f32 = 34.0;
const MENU_LIST_HEIGHT: f32 = 7.5 * MENU_ROW_HEIGHT;
const MAX_WORKERS: std::ops::RangeInclusive<u32> = 1..=32;
const MAX_FOLLOWUPS: std::ops::RangeInclusive<u32> = 0..=32;

/// The muted line under a field label.
fn hint(theme: &Theme, text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(11.5))
        .text_color(theme.text_faint)
        .child(text.into())
}

/// A field label with an optional hint under it and a control on the right.
fn field_heading(
    theme: &Theme,
    label: &'static str,
    detail: Option<&'static str>,
    trailing: Option<AnyElement>,
) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(widgets::field_label(theme, label))
                .children(detail.map(|d| hint(theme, d))),
        )
        .children(trailing)
}

/// One project as the repository picker lists it.
#[derive(Clone, Debug, PartialEq)]
struct RepoChoice {
    space_id: String,
    device_id: String,
    /// `owner/repo` when the project has a hosted remote, else its name.
    name: String,
    path: String,
    /// Whether `name` came from the remote rather than the folder.
    hosted: bool,
    /// Set when the projects span more than one device.
    device: Option<String>,
}

/// `owner/repo` from a stamped remote (`host/owner/repo`).
fn remote_name(remote: &str) -> Option<String> {
    let (_host, path) = remote.trim_end_matches(".git").split_once('/')?;
    let mut segments = path.split('/').filter(|s| !s.is_empty());
    let owner = segments.next()?;
    let repo = segments.next()?;
    Some(format!("{owner}/{repo}"))
}

fn space_name(space: &zuse_protocol::Space) -> (String, bool) {
    match space.remote_repository.as_deref().and_then(remote_name) {
        Some(name) => (name, true),
        None => (space.display_name().to_owned(), false),
    }
}

fn repo_choices(
    spaces: &[zuse_protocol::Space],
    devices: &[zuse_protocol::Device],
) -> Vec<RepoChoice> {
    let several = spaces.iter().any(|s| {
        spaces
            .first()
            .is_some_and(|first| first.device_id != s.device_id)
    });
    spaces
        .iter()
        .map(|space| {
            let (name, hosted) = space_name(space);
            RepoChoice {
                space_id: space.id.clone(),
                device_id: space.device_id.clone(),
                name,
                path: space.path.clone(),
                hosted,
                device: several.then(|| {
                    devices
                        .iter()
                        .find(|d| d.id == space.device_id)
                        .map(|d| d.name.clone())
                        .unwrap_or_else(|| space.device_id.clone())
                }),
            }
        })
        .collect()
}

/// Indices of the choices whose name or path contains the query, ignoring
/// case. Name and path prefixes rank first; order is otherwise kept.
fn filter_repo_choices(query: &str, choices: &[RepoChoice]) -> Vec<usize> {
    let mut ranked: Vec<(usize, usize)> = choices
        .iter()
        .enumerate()
        .filter_map(|(index, choice)| {
            let name = popover::match_rank(query, &choice.name);
            let path = popover::match_rank(query, &choice.path);
            name.into_iter().chain(path).min().map(|rank| (rank, index))
        })
        .collect();
    ranked.sort();
    ranked.into_iter().map(|(_, index)| index).collect()
}

/// Switch a repository on or off. Returns whether it is now selected.
fn toggle_repository(selected: &mut Vec<InternRepository>, choice: &RepoChoice) -> bool {
    if selected.iter().any(|r| r.space_id == choice.space_id) {
        selected.retain(|r| r.space_id != choice.space_id);
        false
    } else {
        selected.push(InternRepository {
            space_id: choice.space_id.clone(),
            device_id: choice.device_id.clone(),
        });
        true
    }
}

fn step_limit(value: u32, delta: i32, range: &std::ops::RangeInclusive<u32>) -> u32 {
    value
        .saturating_add_signed(delta)
        .clamp(*range.start(), *range.end())
}

fn labelled(
    theme: &Theme,
    label: &'static str,
    input: Entity<ComposerInput>,
    min_height: f32,
    cx: &App,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(LABEL_GAP))
        .child(widgets::field_label(theme, label))
        .child(text_box(input, min_height, cx))
}

fn chip(
    id: impl Into<SharedString>,
    label: String,
    active: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .role(gpui::Role::RadioButton)
        .aria_label(SharedString::from(label.clone()))
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(26.0))
        .px(px(10.0))
        .rounded_full()
        .border_1()
        .cursor_pointer()
        .text_size(crate::typography::ui_rems(12.0))
        .when(active, |d| {
            d.border_color(theme.border_strong)
                .bg(theme.element_active)
                .text_color(theme.text_strong)
                .child(
                    icon(icons::CHECK)
                        .size(px(11.0))
                        .flex_none()
                        .text_color(theme.text_strong),
                )
        })
        .when(!active, |d| {
            d.border_color(theme.border)
                .text_color(theme.text_muted)
                .hover(|d| d.text_color(theme.text))
        })
        .child(label)
}

fn cloud_project_name(project: &serde_json::Value) -> String {
    project["repositoryIdentity"]
        .as_str()
        .or_else(|| project["projectId"].as_str())
        .unwrap_or_default()
        .to_owned()
}

/// An on/off switch for one form setting.
fn switch(
    id: &'static str,
    label: &'static str,
    on: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    widgets::toggle_switch(theme, on, id)
        .id(id)
        .role(gpui::Role::Switch)
        .aria_label(label)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .tab_index(0)
        .cursor_pointer()
}

/// The frame of one row in a New Intern dropdown.
fn menu_choice(
    id: SharedString,
    label: &str,
    highlighted: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .aria_label(SharedString::from(label.to_owned()))
        .h(px(MENU_ROW_HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .text_size(px(13.0))
        .when(highlighted, |d| d.bg(theme.element_hover))
        .hover(|d| d.bg(theme.element_hover))
}

/// A 44px-tall New Intern field whose whole frame focuses its input.
fn look_field(input: Entity<ComposerInput>, min_height: f32, cx: &App) -> gpui::Div {
    let focus = input.focus_handle(cx);
    look::field()
        .h_auto()
        .min_h(px(min_height))
        .py(px(10.0))
        .cursor_text()
        .text_size(px(14.0))
        .child(div().flex_1().min_w_0().child(input))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            let focus = focus.clone();
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        })
}

impl Shell {
    /// On the New Intern page.
    pub(super) fn creating_intern(&self) -> bool {
        matches!(self.route, Route::Intern)
    }

    /// Whether the right panel is editing the selected Intern.
    pub(super) fn intern_editor_open(&self, cx: &App) -> bool {
        matches!(self.route, Route::Chat)
            && self.selected_intern(cx).is_some_and(|intern| {
                self.intern_ui
                    .page
                    .as_ref()
                    .and_then(|page| page.target())
                    .is_some_and(|target| target == intern.id)
            })
    }

    pub(super) fn open_intern_editor(&mut self, intern: Intern, cx: &mut Context<Self>) {
        // A teammate messages a team Intern; only its owner changes it.
        if !self.state.read(cx).interns_enabled(cx) || !self.state.read(cx).owns_intern(&intern.id)
        {
            return;
        }
        self.intern_ui.panel_chat = self.front_source(cx).read(cx).selected_chat.clone();
        self.intern_ui.page = Some(self.build_intern_form(Some(intern), Kind::Config, false, cx));
        cx.notify();
    }

    fn build_intern_form(
        &mut self,
        intern: Option<Intern>,
        kind: Kind,
        dialog: bool,
        cx: &mut Context<Self>,
    ) -> Form {
        let state = self.intern_state(cx).read(cx);
        let home = intern
            .as_ref()
            .map(|z| z.config.home_device_id.clone())
            .or_else(|| state.local_device_id.clone())
            .unwrap_or_default();
        let repositories = intern
            .as_ref()
            .map(|z| z.config.repositories.clone())
            .unwrap_or_else(|| {
                state
                    .selected_space_row()
                    .map(|s| {
                        vec![InternRepository {
                            device_id: s.device_id.clone(),
                            space_id: s.id.clone(),
                        }]
                    })
                    .unwrap_or_default()
            });
        let worker_device = intern
            .as_ref()
            .map(|z| z.config.worker_device_id.clone())
            .unwrap_or_else(|| home.clone());
        let id = intern
            .as_ref()
            .map(|z| z.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let face = intern
            .as_ref()
            .map(intern_avatar)
            .unwrap_or_else(|| InternFace::mascot(intern_mascots::default_avatar(&id)));
        let (avatar, image) = (face.avatar, face.image.map(String::from));
        let mut subscriptions = vec![];
        let inputs = fields(&kind, intern.as_ref())
            .into_iter()
            .map(|(placeholder, value, lines)| {
                let input = cx.new(|cx| {
                    match lines {
                        Lines::Single => {
                            ComposerInput::with_context(placeholder, "ProjectForm", cx)
                                .with_single_line()
                        }
                        Lines::Prose => ComposerInput::new(placeholder, cx).with_enter_newline(),
                        Lines::Message => ComposerInput::new(placeholder, cx),
                    }
                    .with_tab_stop()
                });
                input.update(cx, |input, cx| input.set_text(value, cx));
                subscriptions.push(cx.subscribe(
                    &input,
                    move |this: &mut Shell, _, event: &ComposerInputEvent, cx| match event {
                        ComposerInputEvent::Submitted => this.submit_intern_form(dialog, cx),
                        ComposerInputEvent::Edited => cx.notify(),
                        _ => {}
                    },
                ));
                input
            })
            .collect();
        let repo_search = matches!(kind, Kind::Config).then(|| {
            let input = cx.new(|cx| {
                ComposerInput::with_context("Search by name or path", "PaletteSearch", cx)
                    .with_text_metrics(crate::typography::TEXT_XS, 16.0)
                    .with_accessibility_role(gpui::Role::SearchInput)
                    .with_single_line()
                    .with_tab_stop()
            });
            subscriptions.push(cx.subscribe(
                &input,
                |this: &mut Shell, input, event: &ComposerInputEvent, cx| {
                    if matches!(event, ComposerInputEvent::Edited) {
                        let searching = !input.read(cx).text().trim().is_empty();
                        if let Some(form) = this.intern_ui.page.as_mut() {
                            // Typing highlights the best match, so Enter picks it.
                            form.repo_active = searching.then_some(0);
                            form.repo_scroll.scroll_to_item(0);
                        }
                        cx.notify();
                    }
                },
            ));
            input
        });
        let (max_workers, max_followups) = intern
            .as_ref()
            .map(|z| (z.config.max_concurrent_workers, z.config.max_followups))
            .unwrap_or((zuse_protocol::interns::DEFAULT_MAX_CONCURRENT_WORKERS, 3));
        let cloud = intern.as_ref().is_some_and(|z| {
            self.state
                .read(cx)
                .cloud_intern_workspaces
                .contains_key(&z.id)
        });
        Form {
            weekly_review: intern.as_ref().is_some_and(|z| z.config.weekly_review),
            auto_memory: intern.as_ref().is_none_or(|z| z.config.auto_memory),
            collaborators: intern
                .as_ref()
                .map(|z| z.config.collaborators.clone())
                .unwrap_or_default(),
            id,
            intern,
            kind,
            inputs,
            repositories,
            space: None,
            home,
            cloud,
            cloud_project: None,
            worker_device,
            model: None,
            model_picker: None,
            avatar,
            image,
            known_spaces: None,
            repo_search,
            repo_active: None,
            repo_scroll: gpui::ScrollHandle::new(),
            page_scroll: gpui::ScrollHandle::new(),
            open: None,
            max_workers,
            max_followups,
            template_id: None,
            refused: None,
            focus_pending: true,
            _subscriptions: subscriptions,
        }
    }

    /// Visual fixture hook: open New Intern.
    pub fn fixture_open_new_intern(&mut self, cx: &mut Context<Self>) {
        self.open_new_intern(cx);
    }

    /// Visual fixture hook: type into the repository search.
    pub fn fixture_search_repositories(&mut self, query: &str, cx: &mut Context<Self>) -> bool {
        let Some(form) = self.intern_ui.page.as_mut() else {
            return false;
        };
        let Some(input) = form.repo_search.clone() else {
            return false;
        };
        form.open = None;
        input.update(cx, |input, cx| input.set_text(query, cx));
        self.intern_ui.form_menu.open(FormMenu::Projects);
        true
    }

    /// Visual fixture hook: scroll New Intern to its end.
    pub fn fixture_scroll_intern_page(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.intern_ui.page.as_ref() {
            form.page_scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    /// Visual fixture hook: open the "Runs on" menu, or the character picker.
    pub fn fixture_open_intern_choices(&mut self, character: bool, cx: &mut Context<Self>) {
        if let Some(form) = self.intern_ui.page.as_mut() {
            form.open = character.then_some(Section::Character);
        }
        if !character {
            self.open_intern_dropdown(FormMenu::Machine, cx);
        }
        cx.notify();
    }

    /// Visual fixture hook: New Intern's Model field.
    pub fn fixture_intern_model_picker(&self) -> Option<Entity<crate::pickers::Pickers>> {
        let (_, picker, _) = self.intern_ui.page.as_ref()?.model_picker.as_ref()?;
        Some(picker.clone())
    }

    pub(super) fn open_new_intern(&mut self, cx: &mut Context<Self>) {
        if !self.state.read(cx).interns_enabled(cx) {
            return;
        }
        self.nav.push(NavEntry::NewIntern);
        self.show_new_intern(cx);
    }

    /// Land on New Intern, keeping a draft the user walked away from.
    pub(super) fn show_new_intern(&mut self, cx: &mut Context<Self>) {
        if !self.state.read(cx).interns_enabled(cx) {
            return;
        }
        match self.intern_ui.page.as_mut() {
            Some(page) if page.target().is_none() => page.focus_pending = true,
            _ => self.intern_ui.page = Some(self.build_intern_form(None, Kind::Config, false, cx)),
        }
        // Back on a Cloud draft: agents may have been connected meanwhile.
        if self.intern_ui.page.as_ref().is_some_and(|page| page.cloud) {
            let pickers = self.chat(cx).composer().read(cx).pickers().clone();
            pickers.update(cx, |pickers, cx| pickers.prepare_cloud_intern(cx));
        }
        self.intern_ui.dialog = None;
        self.intern_ui.form_menu = Default::default();
        self.set_voice_stage_open(false, cx);
        self.set_route(Route::Intern, cx);
        cx.notify();
    }

    /// Discard the page and return to wherever it was opened from.
    pub(super) fn leave_intern_page(&mut self, cx: &mut Context<Self>) {
        self.intern_ui.page = None;
        self.intern_ui.form_menu = Default::default();
        if !matches!(self.route, Route::Intern) {
            return;
        }
        if self.nav.can_back() {
            self.navigate_back(cx);
        } else {
            self.apply_nav(NavEntry::Chat(String::new()), cx);
        }
    }

    pub(super) fn open_intern_dialog(
        &mut self,
        intern: Intern,
        kind: Kind,
        cx: &mut Context<Self>,
    ) {
        if !self.state.read(cx).interns_enabled(cx) {
            return;
        }
        self.intern_ui.dialog = Some(self.build_intern_form(Some(intern), kind, true, cx));
        cx.notify();
    }

    /// The model a new Intern's coordinator would remember as its default:
    /// the default model from Settings, else the selected chat's. `None`
    /// when neither names one.
    fn intern_default_model(&self, cx: &App) -> Option<InternModel> {
        let chosen = crate::settings::default_model(cx).map(|preferred| InternModel {
            harness: String::from(preferred.provider.clone()),
            model: Some(preferred.model.clone()),
            model_options: Some(preferred.model_options.clone()),
        });
        chosen.or_else(|| {
            let config = self
                .intern_state(cx)
                .read(cx)
                .selected_chat_row()?
                .config
                .clone()?;
            Some(InternModel {
                harness: String::from(config.harness),
                model: config.model,
                model_options: Some(zuse_providers::claude::connection_options(
                    &config.model_options,
                )),
            })
        })
    }

    /// The model a person chose for a new cloud Intern: the one picked in
    /// the form, else the default model from Settings. The selected chat's
    /// model is no choice for an Intern.
    fn cloud_intern_pick(&self, cx: &App) -> Option<InternModel> {
        self.picked_intern_model().or_else(|| {
            crate::settings::default_model(cx).map(|preferred| InternModel {
                harness: String::from(preferred.provider.clone()),
                model: Some(preferred.model.clone()),
                model_options: Some(preferred.model_options.clone()),
            })
        })
    }

    /// The model picked in the New Intern form.
    fn picked_intern_model(&self) -> Option<InternModel> {
        self.intern_ui.page.as_ref()?.model.clone()
    }

    /// The coordinator a new Intern is created with. On Cloud the chosen
    /// model, which the launch runs or refuses (see `send_intern_command`),
    /// or none for the workspace's own; on a computer the picked model, else
    /// the default, else Claude Code.
    fn new_intern_coordinator(&self, cloud: bool, cx: &App) -> InternModel {
        if cloud {
            return self.cloud_intern_pick(cx).unwrap_or(InternModel {
                harness: String::new(),
                model: None,
                model_options: None,
            });
        }
        self.picked_intern_model()
            .or_else(|| self.intern_default_model(cx))
            .unwrap_or_else(|| InternModel {
                harness: "claude-code".into(),
                model: None,
                model_options: Default::default(),
            })
    }

    /// The model a new cloud Intern's coordinator launches on, with the
    /// account it runs on, if this workspace can launch the chosen one.
    fn cloud_intern_launch_model(&self, cx: &App) -> Option<InternModel> {
        let choice = self
            .chat(cx)
            .composer()
            .read(cx)
            .pickers()
            .read(cx)
            .cloud_intern_choice(self.cloud_intern_pick(cx).as_ref())
            .ok()?;
        let mut options = choice.model_options.clone();
        if let Some(account) = choice.connection_id() {
            options.insert(zuse_protocol::AGENT_ACCOUNT_OPTION.into(), account.into());
        }
        Some(InternModel::for_launch(
            choice.agent,
            &choice.model,
            &options,
        ))
    }

    /// New Intern's Model field, kept on the computer the form runs on and
    /// showing the model Create uses.
    fn intern_model_picker(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::pickers::Pickers>> {
        let form = self.intern_ui.page.as_ref()?;
        let (cloud, home) = (form.cloud, form.home.clone());
        let model = cloud
            .then(|| self.cloud_intern_launch_model(cx))
            .flatten()
            .unwrap_or_else(|| self.new_intern_coordinator(cloud, cx));
        let choice = zuse_protocol::ChatConfig {
            harness: zuse_protocol::HarnessId::try_from(model.harness)
                .unwrap_or(zuse_protocol::HarnessId::ClaudeCode),
            model: model.model,
            reasoning: None,
            model_options: model.model_options.unwrap_or_default(),
            sandbox: Default::default(),
            plan: false,
        };
        // Cloud offers belong to the account; a computer lists its own agents,
        // and those of the devices it knows.
        let state = if cloud {
            self.state.clone()
        } else {
            self.intern_state(cx)
        };
        let device = (!cloud && state.read(cx).local_device_id.as_deref() != Some(home.as_str()))
            .then_some(home)
            .filter(|home| !home.is_empty());
        let shown = self.intern_ui.page.as_ref()?.model_picker.as_ref();
        if let Some((_, picker, _)) = shown.filter(|(on_cloud, ..)| *on_cloud == cloud) {
            let picker = picker.clone();
            picker.update(cx, |picker, cx| {
                picker.set_automation_state(state, choice, device, cx)
            });
            return Some(picker);
        }
        let picker =
            cx.new(|cx| crate::pickers::Pickers::new_for_intern(state, choice, device, cloud, cx));
        let picks = cx.subscribe(
            &picker,
            |this, _, picked: &crate::pickers::AutomationModelPicked, cx| {
                this.intern_model_picked(picked, cx)
            },
        );
        self.intern_ui.page.as_mut()?.model_picker = Some((cloud, picker.clone(), picks));
        Some(picker)
    }

    fn intern_model_picked(
        &mut self,
        picked: &crate::pickers::AutomationModelPicked,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self.intern_ui.page.as_mut() {
            form.model = Some(InternModel {
                harness: String::from(picked.0.harness.clone()),
                model: picked.0.model.clone(),
                model_options: Some(picked.0.model_options.clone()),
            });
            form.refused = None;
        }
        cx.notify();
    }

    /// Why a new cloud Intern cannot be created on the model the form shows.
    /// Create starts nothing while this stands.
    fn new_intern_model_refusal(&self, cx: &App) -> Option<String> {
        let page = self.intern_ui.page.as_ref()?;
        if !page.cloud || page.intern.is_some() {
            return None;
        }
        self.chat(cx)
            .composer()
            .read(cx)
            .pickers()
            .read(cx)
            .cloud_intern_refusal(self.cloud_intern_pick(cx).as_ref())
    }

    pub(super) fn intern_thread_model(&self, intern: &Intern, cx: &App) -> InternModel {
        self.intern_state(cx)
            .read(cx)
            .chats
            .iter()
            .find(|c| c.id == intern.coordinator_chat_id)
            .and_then(|c| c.config.clone())
            .map(|config| InternModel {
                harness: String::from(config.harness),
                model: config.model,
                model_options: Some(zuse_providers::claude::connection_options(
                    &config.model_options,
                )),
            })
            .unwrap_or_else(|| intern.config.coordinator_model.clone())
    }

    pub(super) fn submit_intern_form(&mut self, dialog: bool, cx: &mut Context<Self>) {
        let form = if dialog {
            self.intern_ui.dialog.as_ref()
        } else {
            self.intern_ui.page.as_ref()
        };
        let Some(form) = form else {
            return;
        };
        let values: Vec<String> = form
            .inputs
            .iter()
            .map(|i| i.read(cx).text().to_owned())
            .collect();
        let error = |this: &mut Self, text: &'static str, cx: &mut Context<Self>| {
            this.show_notice(crate::toast::ToastKind::Error, text, cx)
        };
        // Revisions also move for decisions and worker activity, so a form that
        // has been open a while still writes against the current one.
        let latest = form.intern.as_ref().and_then(|intern| {
            self.intern_state(cx)
                .read(cx)
                .interns
                .iter()
                .find(|z| z.id == intern.id)
                .cloned()
        });
        if form.intern.is_some() && latest.is_none() {
            error(self, "This Intern no longer exists", cx);
            return;
        }
        let revision = latest.as_ref().map(|z| z.revision);
        let folder_ids = form.intern.as_ref().and_then(|z| z.folder_ids.as_ref());
        let mut after = if dialog {
            InternAfter::CloseDialog
        } else {
            InternAfter::LeavePage
        };
        let action = match &form.kind {
            Kind::Config => {
                let name = values[0].trim().to_owned();
                if name.is_empty() {
                    error(self, "Give this Intern a name", cx);
                    return;
                }
                let (home_device_id, repositories, worker_device_id) = (
                    form.home.clone(),
                    form.repositories.clone(),
                    form.worker_device.clone(),
                );
                let (max_concurrent_workers, max_followups) =
                    (form.max_workers, form.max_followups);
                let purpose = values[1].clone();
                let avatar = Some(form.avatar.clone());
                let avatar_image = form.image.clone();
                match latest {
                    Some(intern) => InternAction::Configure {
                        config: InternConfig {
                            name,
                            purpose,
                            home_device_id,
                            repositories,
                            worker_device_id,
                            max_concurrent_workers,
                            max_followups,
                            avatar,
                            avatar_image,
                            weekly_review: form.weekly_review,
                            auto_memory: form.auto_memory,
                            collaborators: form.collaborators.clone(),
                            ..intern.config
                        },
                    },
                    None => {
                        after = InternAfter::Created;
                        InternAction::Create {
                            config: InternConfig {
                                weekly_review: form.weekly_review,
                                auto_memory: form.auto_memory,
                                collaborators: vec![],
                                name,
                                purpose,
                                home_device_id,
                                repositories,
                                // The coordinator's composer changes this later.
                                coordinator_model: self.new_intern_coordinator(form.cloud, cx),
                                worker_device_id,
                                max_concurrent_workers,
                                max_followups,
                                avatar,
                                avatar_image,
                            },
                        }
                    }
                }
            }
            Kind::File(file) => {
                let (path, content) = if file.version == 0 {
                    (values[0].trim().to_owned(), values[1].clone())
                } else {
                    (file.path.clone(), values[0].clone())
                };
                if path.is_empty() {
                    error(self, "Name the document", cx);
                    return;
                }
                InternAction::WriteFile {
                    path,
                    content,
                    expected_version: file.version,
                }
            }
            Kind::Folder(_) => {
                let path = values[0].trim().trim_end_matches('/').to_owned();
                if path.is_empty() {
                    error(self, "Name the folder", cx);
                    return;
                }
                InternAction::CreateFolder { path }
            }
            Kind::Move {
                path,
                folder,
                version,
                files,
            } => {
                let to = values[0].trim().trim_end_matches('/').to_owned();
                if to.is_empty() || &to == path {
                    error(self, "Choose a different name or folder", cx);
                    return;
                }
                if *folder {
                    InternAction::MoveFolder {
                        path: path.clone(),
                        to,
                        files: folder_confirmation(files, path, &[], folder_ids),
                    }
                } else {
                    InternAction::MoveFile {
                        path: path.clone(),
                        to,
                        expected_version: *version,
                    }
                }
            }
            Kind::Delete {
                path,
                folder,
                version,
                files,
                folders,
            } => {
                if *folder {
                    InternAction::DeleteFolder {
                        path: path.clone(),
                        files: folder_confirmation(files, path, folders, folder_ids),
                    }
                } else {
                    InternAction::DeleteFile {
                        path: path.clone(),
                        expected_version: *version,
                    }
                }
            }
            Kind::Decision(decision) => {
                let answer = values[0].trim().to_owned();
                if answer.is_empty() {
                    error(self, "Write an answer first", cx);
                    return;
                }
                let mut decision = decision.clone();
                decision.answer = Some(answer);
                InternAction::Decide { decision }
            }
            Kind::Thread(Some(chat_id)) => {
                let text = values[0].trim().to_owned();
                if text.is_empty() {
                    error(self, "Write a message first", cx);
                    return;
                }
                InternAction::MessageWorker {
                    chat_id: chat_id.clone(),
                    text,
                    automatic: false,
                }
            }
            Kind::Thread(None) => {
                let objective = values[0].trim().to_owned();
                if objective.is_empty() {
                    error(self, "Describe what the thread should do", cx);
                    return;
                }
                let repository = form
                    .repositories
                    .iter()
                    .find(|r| Some(&r.space_id) == form.space.as_ref())
                    .or_else(|| {
                        form.repositories
                            .iter()
                            .find(|r| r.device_id == form.worker_device)
                    })
                    .or(form.repositories.first());
                let Some(repository) = repository else {
                    error(self, "Add a repository to this Intern first", cx);
                    return;
                };
                let intern = latest.as_ref().or(form.intern.as_ref()).unwrap();
                let base = values[1].trim();
                InternAction::Delegate {
                    issue_id: None,
                    worker: InternWorker {
                        chat_id: String::new(),
                        device_id: repository.device_id.clone(),
                        space_id: repository.space_id.clone(),
                        objective,
                        followups: 0,
                        queue_position: None,
                    },
                    model: self.intern_thread_model(intern, cx),
                    reasoning: None,
                    base: if base.is_empty() {
                        "HEAD".into()
                    } else {
                        base.to_owned()
                    },
                }
            }
        };
        let id = form.id.clone();
        self.send_intern_command(id, revision, action, after, cx);
    }

    /// Create waits, busy, while the Cloud offers a new cloud Intern
    /// launches on are still being read, then goes ahead with what they say
    /// (a real refusal is shown then). A list still loading is no error.
    fn create_once_cloud_offers_load(
        &mut self,
        id: String,
        expected_revision: Option<u32>,
        action: InternAction,
        after: InternAfter,
        cx: &mut Context<Self>,
    ) {
        let pickers = self.chat(cx).composer().read(cx).pickers().clone();
        self.intern_ui.pending = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            while started.elapsed() < std::time::Duration::from_secs(60)
                && cx.update(|cx| pickers.read(cx).cloud_offers_loading())
            {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
            }
            let _ = this.update(cx, |this, cx| {
                this.intern_ui.pending = false;
                // The member left the draft meanwhile: nothing to create.
                if this
                    .intern_ui
                    .page
                    .as_ref()
                    .is_none_or(|page| page.id != id)
                {
                    cx.notify();
                    return;
                }
                if pickers.read(cx).cloud_offers_loading() {
                    this.show_notice(
                        crate::toast::ToastKind::Error,
                        "Cloud is taking long to answer. Try again.",
                        cx,
                    );
                    return;
                }
                this.send_intern_command(id, expected_revision, action, after, cx);
            });
        })
        .detach();
    }

    pub(super) fn send_intern_command(
        &mut self,
        id: String,
        expected_revision: Option<u32>,
        action: InternAction,
        after: InternAfter,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = self
            .state
            .read(cx)
            .experiment_scope()
            .filter(|scope| settings::interns_enabled(scope, cx))
        else {
            return;
        };
        let from_issue_panel = std::mem::take(&mut self.intern_ui.issue_command);
        if self.intern_ui.pending {
            return;
        }
        if matches!(after, InternAfter::Created)
            && !self.intern_ui.page.as_ref().is_some_and(|f| f.cloud)
        {
            let key = &self.intern_ui.computer;
            if !self.intern_computer_choices(cx).iter().any(|c| {
                c.online && (c.key == *key || (key.is_empty() && c.key == crate::computers::LOCAL))
            }) {
                self.show_notice(
                    crate::toast::ToastKind::Error,
                    "Choose a connected computer",
                    cx,
                );
                return;
            }
        }
        let cloud_create = if matches!(after, InternAfter::Created)
            && self.intern_ui.page.as_ref().is_some_and(|f| f.cloud)
        {
            let projects = self.state.read(cx).cloud_sidebar_projects(cx);
            let project = self
                .intern_ui
                .page
                .as_ref()
                .and_then(|f| f.cloud_project.clone())
                .or_else(|| (projects.len() == 1).then(|| projects[0].clone()));
            let Some(project) = project else {
                self.show_notice(crate::toast::ToastKind::Error, "Choose a Cloud project", cx);
                return;
            };
            let pickers = self.chat(cx).composer().read(cx).pickers().clone();
            // The form shows this model: the launch runs it, or is refused
            // with what to connect or choose. Nothing else starts instead.
            let default = match &action {
                InternAction::Create { config } => {
                    Some(config.coordinator_model.clone()).filter(|model| !model.harness.is_empty())
                }
                _ => None,
            };
            match pickers.update(cx, |pickers, cx| {
                pickers.cloud_intern_request(&project, default.as_ref(), cx)
            }) {
                Ok(mut request) => {
                    let state = self.state.read(cx);
                    request["expectedAccountId"] = serde_json::json!(state.cloud_user_id());
                    request["expectedOrganizationId"] =
                        serde_json::json!(state.cloud_organization_id());
                    let Some(create) = CloudInternTarget::create(request) else {
                        self.show_notice(
                            crate::toast::ToastKind::Error,
                            "Choose a Cloud project",
                            cx,
                        );
                        return;
                    };
                    Some(create)
                }
                Err(crate::pickers::CloudInternRequestError::Refused(error)) => {
                    self.show_notice(crate::toast::ToastKind::Error, error, cx);
                    return;
                }
                Err(crate::pickers::CloudInternRequestError::Loading) => {
                    self.create_once_cloud_offers_load(id, expected_revision, action, after, cx);
                    return;
                }
            }
        } else {
            None
        };
        // A cloud Intern's every call names its computer: a new one for a
        // Intern being created, else the one it lives on.
        let cloud = cloud_create.or_else(|| {
            self.state
                .read(cx)
                .cloud_intern_workspaces
                .get(&id)
                .and_then(|workspace| CloudInternTarget::computer(workspace))
        });
        let engine = if cloud.is_some() {
            crate::computers::local_engine(cx)
        } else {
            self.intern_state(cx).read(cx).engine().cloned()
        };
        let Some(engine) = engine else {
            return;
        };
        let home = self
            .state
            .read(cx)
            .interns
            .iter()
            .find(|z| z.id == id)
            .map(|z| z.config.home_device_id.clone())
            .or_else(|| {
                self.intern_ui
                    .page
                    .as_ref()
                    .filter(|page| page.id == id)
                    .map(|page| page.home.clone())
            });
        // A cloud Intern's coordinator runs on its computer's launch model;
        // the engine seals that into the launch (see `cloud_create_request`).
        let mut command = InternCommand {
            command_id: uuid::Uuid::new_v4().to_string(),
            intern_id: id,
            expected_revision,
            action,
        };
        if let InternAction::Delegate { worker, .. } = &mut command.action {
            worker.chat_id = format!(
                "{}{}",
                zuse_protocol::interns::WORKER_CHAT_PREFIX,
                command.command_id
            );
        }
        if let Some(previous) = &self.intern_ui.retry {
            let mut comparable = command.clone();
            comparable.command_id = previous.command_id.clone();
            comparable.expected_revision = previous.expected_revision;
            if let InternAction::Delegate { worker, .. } = &mut comparable.action {
                worker.chat_id = format!(
                    "{}{}",
                    zuse_protocol::interns::WORKER_CHAT_PREFIX,
                    previous.command_id
                );
            }
            if serde_json::to_value(&comparable).ok() == serde_json::to_value(previous).ok() {
                command = previous.clone();
            }
        }
        self.intern_ui.retry = Some(command.clone());
        let drive = super::interns::DriveStep::after(&command.action)
            .map(|step| (command.intern_id.clone(), step));
        let command_id = command.command_id.clone();
        let deleting =
            matches!(command.action, InternAction::Delete).then(|| command.intern_id.clone());
        let mut params = serde_json::to_value(command).unwrap();
        if matches!(after, InternAfter::Created) {
            params["introduce"] = true.into();
        }
        if let Some(cloud) = cloud {
            let state = self.state.read(cx);
            cloud.attach(
                &mut params,
                state.cloud_user_id(),
                state.cloud_organization_id(),
            );
        } else if let Some(home) = home {
            params["targetDeviceId"] = serde_json::json!(home);
        }
        let organization = self
            .state
            .read(cx)
            .cloud_organization_id()
            .map(str::to_owned);
        self.intern_ui.pending = true;
        if let Some(page) = self.intern_ui.page.as_mut() {
            page.refused = None;
        }
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(zuse_protocol::control::INTERN_COMMAND, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.intern_ui.retry.as_ref().is_none_or(|command| command.command_id != command_id)
                    || this.state.read(cx).experiment_scope().as_ref() != Some(&scope)
                    || !settings::interns_enabled(&scope, cx)
                {
                    return;
                }
                this.intern_ui.pending = false;
                if this.state.read(cx).cloud_organization_id() != organization.as_deref() {
                    this.intern_ui.retry = None;
                    cx.notify();
                    return;
                }
                match result {
                    Ok(value) => {
                        this.intern_ui.retry = None;
                        if let Some(panel) =
                            this.intern_ui.issues.as_ref().filter(|_| from_issue_panel)
                        {
                            panel.update(cx, |p, cx| p.committed(cx));
                        }
                        this.intern_ui.loaded = None;
                        if let Some((intern, step)) = drive {
                            this.follow_in_drive(&intern, step, cx);
                        }
                        // Its computer went with it, and every conversation
                        // on it and on its threads' computers: their tabs
                        // close (`close_ended_conversations`).
                        if let Some(deleted) = value["cloudInternDeleted"].as_str() {
                            this.state.update(cx, |state, cx| {
                                state.forget_cloud_intern(deleted);
                                cx.notify();
                            });
                        }
                        if let Some(deleted) = &deleting {
                            this.state.update(cx, |state, cx| {
                                if state.end_intern(deleted) {
                                    cx.notify();
                                }
                            });
                        }
                        if let Some(workspace) = value["cloudWorkspaceId"].as_str().filter(|id| !id.is_empty()) {
                            if let Ok(intern) = serde_json::from_value::<Intern>(value.clone()) {
                                this.state.update(cx, |state, cx| {
                                    // Its computer is the Intern's own, not a chat: the
                                    // next Intern computer list brings its row.
                                    state.cloud_intern_workspaces.insert(intern.id.clone(), workspace.to_owned());
                                    state.interns.retain(|z| z.id != intern.id);
                                    state.interns.push(intern);
                                    cx.notify();
                                });
                            }
                        }
                        let coordinator = serde_json::from_value::<Option<Intern>>(value)
                            .ok()
                            .flatten()
                            .map(|intern| intern.coordinator_chat_id);
                        this.finish_intern_command(after, coordinator, cx);
                    }
                    Err(error) => {
                        // The engine answered: nothing was written, so the
                        // next attempt is a new command at the current revision.
                        if !zuse_protocol::interns::command_outcome_unknown(&error.to_string()) {
                            this.intern_ui.retry = None;
                        }
                        if let Some(panel) =
                            this.intern_ui.issues.as_ref().filter(|_| from_issue_panel)
                        {
                            panel.update(cx, |p, cx| p.failed(error.to_string(), cx));
                        }
                        let error = error.to_string();
                        if let Some(current) = this.rebase_file_draft(&error) {
                            this.intern_ui.loaded = None;
                            this.show_notice(
                                crate::toast::ToastKind::Error,
                                format!("This file changed while you were editing. Your draft is kept; saving again replaces version {current}."),
                                cx,
                            )
                        } else if let Some(page) = this
                            .intern_ui
                            .page
                            .as_mut()
                            .filter(|_| matches!(after, InternAfter::Created))
                        {
                            // The dialog says it and stays: a toast is gone
                            // before anyone who waited looks up.
                            page.refused = Some(error.into());
                        } else {
                            this.show_notice(crate::toast::ToastKind::Error, error, cx)
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// After a file version conflict, points the open editor at the current
    /// version so the kept draft can be saved over it. Returns that version.
    fn rebase_file_draft(&mut self, error: &str) -> Option<u32> {
        let current: u32 = error
            .split_once("current version is ")?
            .1
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()?;
        let Some(Form {
            kind: Kind::File(file),
            ..
        }) = self.intern_ui.dialog.as_mut()
        else {
            return None;
        };
        if !error.contains(&format!("conflict on {}:", file.path)) {
            return None;
        }
        file.version = current;
        Some(current)
    }

    fn finish_intern_command(
        &mut self,
        after: InternAfter,
        coordinator: Option<String>,
        cx: &mut Context<Self>,
    ) {
        match after {
            InternAfter::Stay => {}
            InternAfter::CloseDialog => self.intern_ui.dialog = None,
            InternAfter::LeavePage => self.leave_intern_page(cx),
            InternAfter::Created => {
                self.intern_ui.page = None;
                if let Some(chat) = coordinator.filter(|_| matches!(self.route, Route::Intern)) {
                    if self.open_cloud_intern_chat(&chat, cx) {
                        return;
                    }
                    let computer = &self.intern_ui.computer;
                    let entry = if computer.is_empty() || computer == crate::computers::LOCAL {
                        NavEntry::Chat(chat)
                    } else {
                        NavEntry::ComputerChat(crate::computers::ChatRef::new(
                            computer.clone(),
                            chat,
                        ))
                    };
                    self.nav.replace(entry.clone());
                    self.apply_nav(entry, cx);
                }
            }
            InternAfter::OpenCoordinator => {
                if let Some(chat) = coordinator {
                    self.open_chat(chat, cx);
                }
            }
        }
    }

    fn intern_avatar_picker(
        &self,
        current: &InternAvatar,
        image: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Picking a robot or colour means "use the robot", so it also clears
        // a picture; the robot stays the fallback either way.
        let set = |avatar: InternAvatar| {
            cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, _, cx| {
                if let Some(form) = this.intern_ui.page.as_mut() {
                    form.avatar = avatar.clone();
                    form.image = None;
                }
                cx.notify();
            })
        };
        let mut mascots = div().flex().flex_wrap().gap(px(6.0));
        for mascot in intern_mascots::MASCOTS {
            let avatar = InternAvatar {
                mascot: mascot.id.into(),
                color: current.color.clone(),
            };
            let active = !image && mascot.id == current.mascot;
            let label = format!("{}: {}", mascot.name, mascot.about);
            mascots = mascots.child(
                div()
                    .id(SharedString::from(format!("intern-mascot-{}", mascot.id)))
                    .role(gpui::Role::RadioButton)
                    .aria_label(SharedString::from(label.clone()))
                    .tip(label)
                    .size(px(42.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.0))
                    .border_2()
                    .cursor_pointer()
                    .when(active, |d| d.border_color(theme.text_strong))
                    .when(!active, |d| {
                        d.border_color(gpui::transparent_black())
                            .hover(|d| d.border_color(theme.border_strong))
                    })
                    .child(intern_mascot(&InternFace::mascot(avatar.clone()), 32.0))
                    .on_click(set(avatar.clone())),
            );
        }
        let mut colors = div().flex().items_center().gap(px(6.0));
        for color in intern_mascots::COLORS {
            let active = !image && color.id == current.color;
            colors = colors.child(
                div()
                    .id(SharedString::from(format!("intern-color-{}", color.id)))
                    .role(gpui::Role::RadioButton)
                    .aria_label(color.id)
                    .size(px(22.0))
                    .p(px(3.0))
                    .rounded_full()
                    .border_1()
                    .cursor_pointer()
                    .border_color(if active {
                        theme.text_strong
                    } else {
                        gpui::transparent_black()
                    })
                    .child(div().size_full().rounded_full().bg(gpui::rgb(color.body)))
                    .on_click(set(InternAvatar {
                        mascot: current.mascot.clone(),
                        color: color.id.into(),
                    })),
            );
        }
        let picture = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                widgets::ghost_action(theme)
                    .id("intern-upload-image")
                    .role(gpui::Role::Button)
                    .child(
                        icon(icons::UPLOAD)
                            .size(px(13.0))
                            .text_color(theme.text_muted),
                    )
                    .child(if image {
                        "Replace image"
                    } else {
                        "Upload image"
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.upload_intern_picture(cx))),
            )
            .when(image, |d| {
                d.child(
                    widgets::ghost_action(theme)
                        .id("intern-remove-image")
                        .role(gpui::Role::Button)
                        .child(
                            icon(icons::CLOSE)
                                .size(px(13.0))
                                .text_color(theme.text_muted),
                        )
                        .child("Use robot")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(form) = this.intern_ui.page.as_mut() {
                                form.image = None;
                            }
                            cx.notify();
                        })),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(mascots)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(colors)
                    .child(
                        widgets::ghost_action(theme)
                            .id("intern-shuffle")
                            .role(gpui::Role::Button)
                            .child(
                                icon(icons::REFRESH)
                                    .size(px(13.0))
                                    .text_color(theme.text_muted),
                            )
                            .child("Shuffle")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(form) = this.intern_ui.page.as_mut() {
                                    form.avatar = intern_mascots::default_avatar(
                                        &uuid::Uuid::new_v4().to_string(),
                                    );
                                    form.image = None;
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(picture)
            .into_any_element()
    }

    fn intern_repo_choices(&self, cx: &App) -> Vec<RepoChoice> {
        let state = self.intern_state(cx).read(cx);
        repo_choices(&state.spaces, &state.devices)
    }

    /// The choices the repository search currently shows, in list order.
    fn intern_visible_repos(&self, cx: &App) -> Vec<RepoChoice> {
        let Some(form) = self.intern_ui.page.as_ref() else {
            return vec![];
        };
        let query = form
            .repo_search
            .as_ref()
            .map(|input| input.read(cx).text().to_owned())
            .unwrap_or_default();
        let choices = self.intern_repo_choices(cx);
        let mut visible: Vec<RepoChoice> = filter_repo_choices(&query, &choices)
            .into_iter()
            .map(|index| choices[index].clone())
            .collect();
        // Projects on the computer the Intern runs on come first.
        visible.sort_by_key(|choice| choice.device_id != form.home);
        visible
    }

    fn toggle_intern_repository(&mut self, choice: &RepoChoice, cx: &mut Context<Self>) {
        if let Some(form) = self.intern_ui.page.as_mut() {
            toggle_repository(&mut form.repositories, choice);
        }
        cx.notify();
    }

    /// Arrows move the highlight, Enter switches the highlighted repository
    /// and Escape clears the search. Other keys go on to the form.
    fn intern_repo_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let key = popover::classify_key(
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        );
        let visible = self.intern_visible_repos(cx);
        let Some(form) = self.intern_ui.page.as_mut() else {
            return;
        };
        match key {
            popover::MenuKey::Up | popover::MenuKey::Down => {
                let delta = if key == popover::MenuKey::Up { -1 } else { 1 };
                form.repo_active = popover::menu_step(form.repo_active, visible.len(), delta);
                if let Some(active) = form.repo_active {
                    form.repo_scroll.scroll_to_item(active);
                }
            }
            popover::MenuKey::Enter => {
                let Some(choice) = form.repo_active.and_then(|i| visible.get(i)).cloned() else {
                    return;
                };
                self.toggle_intern_repository(&choice, cx);
            }
            popover::MenuKey::Escape => {
                let Some(input) = form.repo_search.clone() else {
                    return;
                };
                if input.read(cx).text().is_empty() && form.repo_active.is_none() {
                    if !self.intern_ui.form_menu.is_open() {
                        return;
                    }
                    self.close_intern_dropdown(cx);
                    cx.stop_propagation();
                    return;
                }
                input.update(cx, |input, cx| input.set_text("", cx));
                form.repo_active = None;
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn intern_repository_picker(
        &self,
        selected: &[InternRepository],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choices = self.intern_repo_choices(cx);
        if choices.is_empty() {
            return widgets::section_card(theme)
                .mt(px(0.0))
                .p(px(16.0))
                .text_size(crate::typography::text_sm())
                .text_color(theme.text_muted)
                .child("No projects yet. Add one from GitHub or a folder on this device.")
                .into_any_element();
        }
        let Some(form) = self.intern_ui.page.as_ref() else {
            return div().into_any_element();
        };
        let Some(search) = form.repo_search.clone() else {
            return div().into_any_element();
        };
        let active = form.repo_active;
        let scroll = form.repo_scroll.clone();
        let query = search.read(cx).text().to_owned();
        let visible = self.intern_visible_repos(cx);

        let search_row = catalog_ui::search_field(theme, None, search.into_any_element())
            .h(px(32.0))
            .when(!query.is_empty(), |field| {
                field.child(
                    div()
                        .id("intern-repo-search-clear")
                        .role(gpui::Role::Button)
                        .aria_label("Clear search")
                        .flex_none()
                        .size(px(18.0))
                        .mr(px(-4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(|d| d.bg(theme.element_hover))
                        .child(
                            icon(icons::CLOSE)
                                .size(px(11.0))
                                .text_color(theme.text_muted),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(form) = this.intern_ui.page.as_mut() {
                                if let Some(input) = form.repo_search.clone() {
                                    input.update(cx, |input, cx| input.set_text("", cx));
                                }
                                form.repo_active = None;
                            }
                            cx.notify();
                        })),
                )
            });

        // Selected repositories, in the order they were switched on.
        let chips = (!selected.is_empty()).then(|| {
            let mut row = div().flex().flex_wrap().gap(px(6.0));
            for repository in selected {
                let choice = choices
                    .iter()
                    .find(|c| c.space_id == repository.space_id)
                    .cloned();
                let label = choice
                    .as_ref()
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| "Removed project".into());
                let device = choice.as_ref().and_then(|c| c.device.clone());
                let space_id = repository.space_id.clone();
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .h(px(26.0))
                        .pl(px(10.0))
                        .pr(px(4.0))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.border_strong)
                        .bg(theme.element_active)
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_strong)
                        .child(label.clone())
                        .children(
                            device.map(|device| div().text_color(theme.text_faint).child(device)),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("intern-repo-chip-{space_id}")))
                                .role(gpui::Role::Button)
                                .aria_label(SharedString::from(format!("Remove {label}")))
                                .size(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .cursor_pointer()
                                .hover(|d| d.bg(theme.element_hover))
                                .child(
                                    icon(icons::CLOSE)
                                        .size(px(10.0))
                                        .text_color(theme.text_muted),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(form) = this.intern_ui.page.as_mut() {
                                        form.repositories.retain(|r| r.space_id != space_id);
                                    }
                                    cx.notify();
                                })),
                        ),
                );
            }
            row
        });

        let list = if visible.is_empty() {
            widgets::section_card(theme)
                .mt(px(0.0))
                .px(px(16.0))
                .py(px(20.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(crate::typography::text_sm())
                        .text_color(theme.text_muted)
                        .child(format!(
                            "No repositories match \u{201c}{}\u{201d}",
                            query.trim()
                        )),
                )
                .child(hint(theme, "Try part of the name or folder path."))
                .into_any_element()
        } else {
            let spaces = self.intern_state(cx).read(cx).spaces.clone();
            let mut rows = div()
                .id("intern-repo-list")
                .role(gpui::Role::List)
                .max_h(px(REPO_LIST_HEIGHT))
                .p(px(4.0))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .overflow_y_scroll()
                .track_scroll(&scroll);
            for (index, choice) in visible.into_iter().enumerate() {
                let checked = selected.iter().any(|r| r.space_id == choice.space_id);
                let highlighted = active == Some(index);
                // The path only when the name alone may not say which
                // checkout it is; the device when there are several.
                let detail = match (&choice.device, choice.hosted) {
                    (Some(device), _) => Some(device.clone()),
                    (None, false) => Some(choice.path.clone()),
                    (None, true) => None,
                };
                let space = spaces.iter().find(|s| s.id == choice.space_id);
                let artwork = div()
                    .size(px(16.0))
                    .flex_none()
                    .rounded(px(4.0))
                    .overflow_hidden()
                    .child(self.project_artwork(space, false, cx));
                rows = rows.child(
                    div()
                        .id(SharedString::from(format!(
                            "intern-repo-{}",
                            choice.space_id
                        )))
                        .role(gpui::Role::CheckBox)
                        .aria_label(SharedString::from(choice.name.clone()))
                        .aria_selected(checked)
                        .h(px(REPO_ROW_HEIGHT))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .when(highlighted, |d| d.bg(theme.element_hover))
                        .hover(|d| d.bg(theme.element_hover))
                        .child(artwork)
                        .child(
                            div()
                                .flex_none()
                                .max_w(px(320.0))
                                .truncate()
                                .text_size(crate::typography::text_sm())
                                .text_color(if checked {
                                    theme.text_strong
                                } else {
                                    theme.text
                                })
                                .child(choice.name.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_faint)
                                .children(detail.map(SensitiveText::new)),
                        )
                        .child(widgets::select_check(theme, checked))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(form) = this.intern_ui.page.as_mut() {
                                form.repo_active = Some(index);
                            }
                            this.toggle_intern_repository(&choice, cx);
                        })),
                );
            }
            widgets::section_card(theme)
                .mt(px(0.0))
                .overflow_hidden()
                .child(rows)
                .into_any_element()
        };

        div()
            .id("intern-repo-picker")
            .flex()
            .flex_col()
            .gap(px(LABEL_GAP))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                this.intern_repo_key(event, cx)
            }))
            .child(search_row)
            .children(chips)
            .child(list)
            .into_any_element()
    }

    /// A − value + control for a bounded count.
    fn intern_stepper(
        &self,
        id: &'static str,
        value: u32,
        range: std::ops::RangeInclusive<u32>,
        set: fn(&mut Form, u32),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let button = |suffix: &'static str, glyph: &'static str, delta: i32, enabled: bool| {
            let range = range.clone();
            div()
                .id(SharedString::from(format!("{id}-{suffix}")))
                .role(gpui::Role::Button)
                .aria_label(if delta < 0 { "Fewer" } else { "More" })
                .size(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .text_size(crate::typography::text_sm())
                .text_color(theme.text_muted)
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .hover(|d| d.bg(theme.element_hover).text_color(theme.text_strong))
                })
                .when(!enabled, |d| d.opacity(0.4))
                .child(glyph)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = this.intern_ui.page.as_mut() {
                        set(form, step_limit(value, delta, &range));
                    }
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .rounded(px(7.0))
            .bg(catalog_ui::control_fill(theme))
            .child(button("less", "\u{2212}", -1, value > *range.start()))
            .child(
                div()
                    .w(px(28.0))
                    .text_center()
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text_strong)
                    .child(value.to_string()),
            )
            .child(button("more", "+", 1, value < *range.end()))
            .into_any_element()
    }

    /// Where a new Intern can run: the connected computers, then Cloud.
    fn intern_machine_rows(&self, cx: &App) -> Vec<PickRow> {
        let Some(form) = self.intern_ui.page.as_ref() else {
            return vec![];
        };
        let choices = self.intern_computer_choices(cx);
        let devices = &self.intern_state(cx).read(cx).devices;
        let mut rows: Vec<PickRow> =
            if choices.is_empty() || (choices.len() == 1 && devices.len() > 1) {
                devices
                    .iter()
                    .map(|device| PickRow {
                        id: format!("intern-device-true-{}", device.id),
                        glyph: icons::MONITOR,
                        label: device.name.clone(),
                        active: !form.cloud && form.home == device.id,
                        enabled: true,
                        pick: Pick::Device(device.id.clone()),
                    })
                    .collect()
            } else {
                choices
                    .into_iter()
                    .map(|choice| PickRow {
                        id: format!("new-intern-computer-{}", choice.key),
                        glyph: icons::MONITOR,
                        label: choice.label,
                        active: !form.cloud && choice.device_id == form.home,
                        enabled: choice.online,
                        pick: Pick::Computer(choice.key, choice.device_id),
                    })
                    .collect()
            };
        rows.push(PickRow {
            id: "new-intern-cloud".into(),
            glyph: icons::CLOUD,
            label: "Cloud".into(),
            active: form.cloud,
            enabled: true,
            pick: Pick::Cloud,
        });
        rows
    }

    fn intern_cloud_project_rows(&self, cx: &App) -> Vec<PickRow> {
        let chosen = self.intern_cloud_project(cx);
        self.state
            .read(cx)
            .cloud_sidebar_projects(cx)
            .into_iter()
            .map(|project| PickRow {
                id: format!(
                    "intern-cloud-project-{}",
                    project["projectId"].as_str().unwrap_or_default()
                ),
                glyph: icons::FOLDER,
                label: cloud_project_name(&project),
                active: chosen
                    .as_ref()
                    .is_some_and(|p| p["projectId"] == project["projectId"]),
                enabled: true,
                pick: Pick::CloudProject(project),
            })
            .collect()
    }

    /// Each paired computer owns its project catalog and its Intern commands.
    /// Keep the identity draft when switching, never carry project access across hosts.
    fn pick_for_intern(&mut self, pick: Pick, cx: &mut Context<Self>) {
        if self.intern_ui.pending {
            return;
        }
        self.close_intern_dropdown(cx);
        let computer = self.intern_ui.computer.clone();
        let Some(form) = self.intern_ui.page.as_mut() else {
            return;
        };
        let ran_on = (form.cloud, form.home.clone());
        match pick {
            Pick::Cloud => {
                form.cloud = true;
                let pickers = self.chat(cx).composer().read(cx).pickers().clone();
                pickers.update(cx, |pickers, cx| pickers.prepare_cloud_intern(cx));
            }
            Pick::Device(id) => {
                form.cloud = false;
                if form.home == form.worker_device {
                    form.worker_device = id.clone();
                }
                form.home = id;
            }
            Pick::Computer(key, device) => {
                form.cloud = false;
                // Coming back from Cloud to the same computer keeps its
                // projects; another computer has its own.
                if form.home != device {
                    form.home = device.clone();
                    form.worker_device = device;
                    form.repositories.clear();
                    form.known_spaces = None;
                }
                self.intern_ui.computer = key;
            }
            Pick::CloudProject(project) => form.cloud_project = Some(project),
        }
        // Another place offers other models.
        let moved = computer != self.intern_ui.computer;
        if let Some(form) = self.intern_ui.page.as_mut()
            && (moved || ran_on != (form.cloud, form.home.clone()))
        {
            form.model = None;
        }
        cx.notify();
    }

    fn open_intern_dropdown(&mut self, menu: FormMenu, cx: &mut Context<Self>) {
        let rows = match menu {
            FormMenu::Machine => self.intern_machine_rows(cx),
            FormMenu::Projects => self.intern_cloud_project_rows(cx),
        };
        self.intern_ui.form_menu_active = rows.iter().position(|row| row.active).unwrap_or(0);
        if let Some(form) = self.intern_ui.page.as_mut() {
            form.repo_active = None;
            form.repo_scroll = gpui::ScrollHandle::new();
            if let Some(input) = form.repo_search.clone() {
                input.update(cx, |input, cx| input.set_text("", cx));
            }
        }
        self.intern_ui.form_menu.open(menu);
        cx.notify();
    }

    fn close_intern_dropdown(&mut self, cx: &mut Context<Self>) {
        if self.intern_ui.form_menu.begin_close() {
            popover::reap_popup(cx, |this: &mut Shell| &mut this.intern_ui.form_menu);
        }
        cx.notify();
    }

    /// The Cloud project a new cloud Intern works on; the only one there is
    /// needs no choosing.
    fn intern_cloud_project(&self, cx: &App) -> Option<serde_json::Value> {
        let chosen = self.intern_ui.page.as_ref()?.cloud_project.clone();
        chosen.or_else(|| {
            let projects = self.state.read(cx).cloud_sidebar_projects(cx);
            (projects.len() == 1).then(|| projects[0].clone())
        })
    }

    /// A New Intern dropdown: a labelled 44px field that opens its menu right
    /// below. Arrows move through a single-choice menu, Enter picks and
    /// Escape closes; the project menu has its own search and keys.
    fn intern_dropdown(
        &self,
        menu: FormMenu,
        value: (&'static str, String, bool),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let cloud = self.intern_ui.page.as_ref().is_some_and(|f| f.cloud);
        let searchable = menu == FormMenu::Projects && !cloud;
        let (id, label) = match menu {
            FormMenu::Machine => ("intern-machine", "Runs on"),
            FormMenu::Projects => ("intern-projects", "Works in"),
        };
        let (glyph, value, placeholder) = value;
        let popup = &self.intern_ui.form_menu;
        let open = popup.as_open() == Some(&menu);
        let rows = move |this: &Self, cx: &App| match menu {
            FormMenu::Machine => this.intern_machine_rows(cx),
            FormMenu::Projects => this.intern_cloud_project_rows(cx),
        };
        let pick_active = move |this: &mut Self, cx: &mut Context<Self>| {
            let active = this.intern_ui.form_menu_active;
            if let Some(row) = rows(this, cx).into_iter().nth(active).filter(|r| r.enabled) {
                this.pick_for_intern(row.pick, cx);
            }
        };
        let trigger = look::field()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(format!("{label}: {value}")))
            .aria_expanded(open)
            .tab_index(0)
            .cursor_pointer()
            .gap(px(10.0))
            .px(px(12.0))
            .hover(|d| d.bg(theme.element_hover.opacity(0.5)))
            .when(open, |d| d.border_color(theme.border_strong))
            .focus_visible(|d| d.border_color(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.intern_ui.form_menu.note_trigger_press()),
            )
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    let was_open = this.intern_ui.form_menu.as_open() == Some(&menu);
                    if event.is_keyboard() && was_open && !searchable {
                        pick_active(this, cx);
                    } else if was_open {
                        this.close_intern_dropdown(cx);
                    } else if this.intern_ui.form_menu.take_press_was_open()
                        && this.intern_ui.form_menu.get() == Some(&menu)
                    {
                        // This press already dismissed it.
                    } else {
                        this.open_intern_dropdown(menu, cx);
                        let search = this
                            .intern_ui
                            .page
                            .as_ref()
                            .and_then(|f| f.repo_search.clone());
                        if let Some(search) = search.filter(|_| searchable) {
                            let focus = search.focus_handle(cx);
                            window.defer(cx, move |window, cx| window.focus(&focus, cx));
                        }
                    }
                }),
            )
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if searchable || this.intern_ui.form_menu.as_open() != Some(&menu) {
                    return;
                }
                let modifiers = event.keystroke.modifiers;
                let key = popover::classify_key(
                    event.keystroke.key.as_str(),
                    modifiers.platform,
                    modifiers.control,
                );
                match key {
                    popover::MenuKey::Up | popover::MenuKey::Down => {
                        let delta = if key == popover::MenuKey::Up { -1 } else { 1 };
                        let count = rows(this, cx).len();
                        let active = Some(this.intern_ui.form_menu_active);
                        this.intern_ui.form_menu_active =
                            popover::menu_step(active, count, delta).unwrap_or(0);
                        if let Some(form) = this.intern_ui.page.as_ref() {
                            form.repo_scroll
                                .scroll_to_item(this.intern_ui.form_menu_active);
                        }
                    }
                    popover::MenuKey::Escape => this.close_intern_dropdown(cx),
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                icon(glyph)
                    .size(px(16.0))
                    .flex_none()
                    .text_color(look::muted()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(14.0))
                    .text_color(if placeholder {
                        look::muted()
                    } else {
                        look::text()
                    })
                    .child(value),
            )
            .child(
                icon(icons::ALT_ARROW_DOWN)
                    .size(px(12.0))
                    .flex_none()
                    .text_color(look::muted()),
            );
        // Fields are 210px wide; project names get more room, growing left so
        // the menu stays inside the dialog.
        let width = if menu == FormMenu::Projects {
            320.0
        } else {
            210.0
        };
        let card = (popup.get() == Some(&menu)).then(|| {
            let content = if searchable {
                self.intern_project_menu(theme, cx)
            } else {
                self.intern_pick_menu(rows(self, cx), theme, cx)
            };
            let card = popover::popover_card(theme)
                .id(SharedString::from(format!("{id}-menu")))
                .w(px(width))
                .flex()
                .flex_col()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_intern_dropdown(cx)))
                .child(content)
                .into_any_element();
            // Above the dialog, which is itself on layer 2.
            let layer = popover::anchored_menu_below_layer(
                format!("{id}-popover"),
                card,
                popup.closing_since(),
                6.0,
                3,
            );
            div()
                .absolute()
                .bottom_0()
                .when(menu == FormMenu::Projects, |d| d.right_0())
                .when(menu == FormMenu::Machine, |d| d.left_0())
                .w(px(width))
                .h_0()
                .child(layer)
        });
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(look::note(label))
            .child(div().relative().child(trigger).children(card))
    }

    /// A single-choice dropdown's rows; picking one closes it.
    fn intern_pick_menu(
        &self,
        rows: Vec<PickRow>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if rows.is_empty() {
            return look::note("No Cloud projects yet. Add one in Settings → Cloud computer.")
                .p(px(8.0))
                .into_any_element();
        }
        let active = self.intern_ui.form_menu_active;
        let scroll = self.intern_ui.page.as_ref().map(|f| f.repo_scroll.clone());
        div()
            .id("intern-pick-list")
            .max_h(px(MENU_LIST_HEIGHT))
            .overflow_y_scroll()
            .when_some(scroll, |d, scroll| d.track_scroll(&scroll))
            .flex()
            .flex_col()
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                let pick = row.pick;
                let enabled = row.enabled;
                menu_choice(row.id.into(), &row.label, index == active, theme)
                    .role(gpui::Role::MenuItemRadio)
                    .aria_selected(row.active)
                    .child(
                        icon(row.glyph)
                            .size(px(15.0))
                            .flex_none()
                            .text_color(look::muted()),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(row.label))
                    .when(!enabled, |d| {
                        d.opacity(0.5)
                            .child(look::note("Offline").text_size(px(12.0)))
                    })
                    .child(widgets::select_check(theme, row.active))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if enabled {
                            this.pick_for_intern(pick.clone(), cx);
                        }
                    }))
            }))
            .into_any_element()
    }

    /// The project dropdown: search, then a checkbox per project, staying
    /// open so several can be picked, then "Add project".
    fn intern_project_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some((form, search)) = self
            .intern_ui
            .page
            .as_ref()
            .and_then(|form| Some((form, form.repo_search.clone()?)))
        else {
            return div().into_any_element();
        };
        let visible = self.intern_visible_repos(cx);
        let searching = !search.read(cx).text().trim().is_empty();
        let spaces = self.intern_state(cx).read(cx).spaces.clone();
        let mut list = div()
            .id("intern-repo-list")
            .role(gpui::Role::List)
            .max_h(px(MENU_LIST_HEIGHT))
            .overflow_y_scroll()
            .track_scroll(&form.repo_scroll)
            .flex()
            .flex_col();
        if visible.is_empty() {
            list = list.child(
                look::note(if searching {
                    "No projects match."
                } else {
                    "No projects yet."
                })
                .px(px(8.0))
                .py(px(10.0)),
            );
        }
        for (index, choice) in visible.into_iter().enumerate() {
            let checked = form
                .repositories
                .iter()
                .any(|r| r.space_id == choice.space_id);
            // Only a project on another computer needs to say where it is.
            let device = choice
                .device
                .clone()
                .filter(|_| choice.device_id != form.home);
            let space = spaces.iter().find(|s| s.id == choice.space_id);
            list = list.child(
                menu_choice(
                    format!("intern-repo-{}", choice.space_id).into(),
                    &choice.name,
                    form.repo_active == Some(index),
                    theme,
                )
                .role(gpui::Role::CheckBox)
                .aria_selected(checked)
                .child(
                    div()
                        .size(px(16.0))
                        .flex_none()
                        .rounded(px(4.0))
                        .overflow_hidden()
                        .child(self.project_artwork(space, false, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(choice.name.clone()),
                )
                .children(device.map(|device| {
                    look::note(device)
                        .text_size(px(12.0))
                        .max_w(px(110.0))
                        .truncate()
                }))
                .child(look::checkbox(checked, false))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_intern_repository(&choice, cx);
                })),
            );
        }
        div()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                this.intern_repo_key(event, cx)
            }))
            .child(popover::search_input_frame(
                theme,
                search.into_any_element(),
            ))
            .child(list)
            .child(popover::picker_divider())
            .child(
                menu_choice("intern-add-project".into(), "Add project", false, theme)
                    .role(gpui::Role::Button)
                    .child(
                        icon(icons::PLUS)
                            .size(px(15.0))
                            .flex_none()
                            .text_color(look::muted()),
                    )
                    .child("Add project…")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_intern_dropdown(cx);
                        this.add_intern_project(cx);
                    })),
            )
            .into_any_element()
    }

    /// Set up another project; the form switches it on once it exists.
    fn add_intern_project(&mut self, cx: &mut Context<Self>) {
        let known = self
            .intern_state(cx)
            .read(cx)
            .spaces
            .iter()
            .map(|s| s.id.clone())
            .collect();
        if let Some(form) = self.intern_ui.page.as_mut() {
            form.known_spaces = Some(known);
        }
        let home = self.intern_ui.page.as_ref().map(|form| form.home.clone());
        self.open_project_setup(home, cx);
    }

    fn intern_device_chips(
        &self,
        selected: &str,
        home: bool,
        locked: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let devices = self.intern_state(cx).read(cx).devices.clone();
        let mut chips = div().flex().flex_wrap().justify_end().gap(px(4.0));
        for device in devices {
            let active = selected == device.id;
            let id = device.id.clone();
            chips = chips.child(
                chip(
                    format!("intern-device-{home}-{id}"),
                    device.name,
                    active,
                    theme,
                )
                .when(locked && !active, |d| d.opacity(0.4))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = this.intern_ui.page.as_mut() {
                        if !home {
                            form.worker_device = id.clone();
                        } else if form.intern.is_none() {
                            if form.home == form.worker_device {
                                form.worker_device = id.clone();
                            }
                            form.home = id.clone();
                        }
                    }
                    cx.notify();
                })),
            );
        }
        chips.into_any_element()
    }

    /// How the coordinator's model reads in Advanced.
    fn intern_model_label(&self, intern: Option<&Intern>, cx: &App) -> String {
        let model = match intern {
            Some(intern) => self.intern_thread_model(intern, cx),
            None => {
                let cloud = self.intern_ui.page.as_ref().is_some_and(|f| f.cloud);
                // On Cloud, what the Launch choice would run it on.
                cloud
                    .then(|| self.cloud_intern_launch_model(cx))
                    .flatten()
                    .unwrap_or_else(|| self.new_intern_coordinator(cloud, cx))
            }
        };
        if model.harness.is_empty() {
            return "Default model".into();
        }
        let harness = zuse_protocol::HarnessId::try_from(model.harness.clone())
            .map(|h| {
                let options = model.model_options.clone().unwrap_or_default();
                crate::pickers::harness_display_name(crate::pickers::entry(h, &options)).to_owned()
            })
            .unwrap_or(model.harness);
        match model.model {
            Some(id) => {
                let label = crate::pickers::model_name(&id);
                format!("{harness} · {label}")
            }
            None => harness,
        }
    }

    /// The fields shared by the New Intern page and the panel editor: name,
    /// what it should do, repositories, then Advanced (collapsed).
    fn intern_form_fields(
        &mut self,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = if compact {
            Theme::of(cx).clone()
        } else {
            Theme::of(cx).for_popup()
        };
        let spaces = self.intern_state(cx).read(cx).spaces.clone();
        let form = self.intern_ui.page.as_mut().unwrap();
        if std::mem::take(&mut form.focus_pending) {
            window.focus(&form.inputs[0].focus_handle(cx), cx);
        }
        if let Some(known) = &form.known_spaces {
            let added: Vec<_> = spaces.iter().filter(|s| !known.contains(&s.id)).collect();
            if !added.is_empty() {
                form.repositories
                    .extend(added.into_iter().map(|space| InternRepository {
                        space_id: space.id.clone(),
                        device_id: space.device_id.clone(),
                    }));
                form.known_spaces = None;
            }
        }
        let avatar = form.avatar.clone();
        let face = InternFace {
            avatar: avatar.clone(),
            image: form.image.clone().map(SharedString::from),
            mood: Default::default(),
        };
        let name = form.inputs[0].clone();
        let purpose = form.inputs[1].clone();
        let editing = form.intern.is_some();
        let selected = form.repositories.clone();
        let open = form.open;
        let selected_template = form.template_id;
        let character_open = compact || open == Some(Section::Character);
        let cloud = form.cloud;
        let (home, worker_device) = (form.home.clone(), form.worker_device.clone());
        let (advanced_open, max_workers, max_followups) = (
            open == Some(Section::Advanced),
            form.max_workers,
            form.max_followups,
        );
        let weekly_review = form.weekly_review;
        let auto_memory = form.auto_memory;
        let collaborators = form.collaborators.clone();
        let intern = form.intern.clone();
        let multiple_devices = self.intern_state(cx).read(cx).devices.len() > 1;
        let wide = intern_dialog_width(window.viewport_size().width) >= TWO_COLUMNS;
        let identity = if compact {
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(intern_mascot(&face, 48.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(labelled(&theme, "Name", name, 36.0, cx)),
                )
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(self.intern_character_button(&face, character_open, &theme, cx))
                .child(
                    look_field(name, look::CONTROL_HEIGHT, cx)
                        .flex_1()
                        .min_w_0(),
                )
        };
        let character = character_open.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .when(compact, |d| {
                    d.child(widgets::field_label(&theme, "Character"))
                })
                .child(self.intern_avatar_picker(&avatar, face.image.is_some(), &theme, cx))
        });
        let purpose = if compact {
            div()
                .flex()
                .flex_col()
                .gap(px(LABEL_GAP))
                .child(field_heading(
                    &theme,
                    "What should it do?",
                    None,
                    Some(hint(&theme, "Optional").into_any_element()),
                ))
                .child(text_box(purpose, 96.0, cx))
        } else {
            look_field(purpose, 108.0, cx).items_start()
        };
        let repositories = compact.then(|| {
            let add = widgets::action_button(&theme, ActionTone::Outlined)
                .id("intern-add-project")
                .role(gpui::Role::Button)
                .child(icon(icons::PLUS).size(px(12.0)).text_color(theme.text))
                .child("Add")
                .on_click(cx.listener(|this, _, _, cx| this.add_intern_project(cx)));
            div()
                .flex()
                .flex_col()
                .gap(px(LABEL_GAP))
                .child(field_heading(
                    &theme,
                    "Repositories",
                    Some("Threads this Intern starts work in the ones you pick."),
                    Some(add.into_any_element()),
                ))
                .child(self.intern_repository_picker(&selected, &theme, cx))
        });

        let row = |title: &'static str, detail: &'static str, control: AnyElement, first| {
            widgets::card_row(&theme, first)
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(widgets::row_title(&theme, title))
                        .child(hint(&theme, detail)),
                )
                .child(control)
        };
        let model = self.intern_model_label(intern.as_ref(), cx);
        let summary = format!("{model} · {max_workers} at once · {max_followups} follow-ups");
        let toggle = div()
            .id("intern-advanced")
            .role(gpui::Role::Button)
            .aria_expanded(advanced_open)
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .child(
                icon(if advanced_open {
                    icons::ALT_ARROW_DOWN
                } else {
                    icons::ALT_ARROW_RIGHT
                })
                .size(px(13.0))
                .flex_none()
                .text_color(theme.text_muted),
            )
            .child(widgets::field_label(&theme, "Advanced"))
            .when(!advanced_open, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(hint(&theme, summary)),
                )
            })
            .on_click(
                cx.listener(|this, _, _, cx| this.toggle_intern_section(Section::Advanced, cx)),
            );
        // The dialog has room for these beside the rest; the panel folds them.
        let advanced = (advanced_open || !compact).then(|| {
            let frame = if compact {
                widgets::section_card(&theme).mt(px(0.0))
            } else {
                div()
            };
            let mut card = frame;
            let mut first = true;
            if compact {
                card = card.child(row(
                    "Model",
                    "Change it later from the Intern's chat",
                    div()
                        .flex_none()
                        .text_size(crate::typography::text_sm())
                        .text_color(theme.text_muted)
                        .child(model)
                        .into_any_element(),
                    std::mem::take(&mut first),
                ));
            }
            if multiple_devices && !cloud {
                if editing {
                    let host = self.intern_device_chips(&home, true, true, &theme, cx);
                    card = card.child(row("Runs on", "Where the Intern itself lives", host, false));
                }
                let workers = self.intern_device_chips(&worker_device, false, false, &theme, cx);
                card = card.child(row(
                    "Threads run on",
                    "Default device for new threads",
                    workers,
                    std::mem::take(&mut first),
                ));
            }
            let workers = self.intern_stepper(
                "intern-max-workers",
                max_workers,
                MAX_WORKERS,
                |form, value| form.max_workers = value,
                &theme,
                cx,
            );
            let followups = self.intern_stepper(
                "intern-max-followups",
                max_followups,
                MAX_FOLLOWUPS,
                |form, value| form.max_followups = value,
                &theme,
                cx,
            );
            let learn = switch("intern-auto-memory", "Automatic memory", auto_memory, &theme)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = this.intern_ui.page.as_mut() {
                    form.auto_memory = !form.auto_memory;
                }
                cx.notify();
            }));
            card = card.child(row(
                "Automatic memory",
                "Saves lasting facts from your messages. Uses model credits.",
                learn.into_any_element(),
                first,
            ));
            let review = switch("intern-memory-review", "Weekly memory review", weekly_review, &theme)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = this.intern_ui.page.as_mut() {
                    form.weekly_review = !form.weekly_review;
                }
                cx.notify();
            }));
            card = card.child(row(
                "Weekly memory review",
                "Review notes and learn reusable skills. Uses model credits.",
                review.into_any_element(),
                false,
            ));
            if let Some(current) = &intern {
                let mut peers = div().flex().flex_wrap().gap(px(6.));
                let mut count = 0;
                for other in self.intern_state(cx).read(cx).interns.iter().filter(|p| {
                    p.id != current.id && p.config.home_device_id == current.config.home_device_id
                }) {
                    let id = other.id.clone();
                    let enabled = collaborators.contains(&id);
                    let label = if enabled && !other.config.collaborators.contains(&current.id) {
                        format!("{} · pending", other.config.name)
                    } else {
                        other.config.name.clone()
                    };
                    count += 1;
                    peers = peers.child(
                        chip(format!("collaborate-{id}"), label, enabled, &theme)
                            .role(gpui::Role::Button)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(form) = this.intern_ui.page.as_mut() {
                                    if form.collaborators.contains(&id) {
                                        form.collaborators.retain(|p| p != &id);
                                    } else {
                                        form.collaborators.push(id.clone());
                                    }
                                }
                                cx.notify();
                            })),
                    );
                }
                if count > 0 {
                    card=card.child(widgets::card_row(&theme,false).flex_col().items_start().gap(px(6.))
                                .child(widgets::row_title(&theme,"Collaborators"))
                                .child(hint(&theme,"Enable on both Interns to exchange questions and read Markdown in each other’s shared/ folder."))
                                .child(peers));
                }
            }
            card.child(row(
                "Threads at once",
                "How many threads it runs in parallel",
                workers,
                false,
            ))
            .child(row(
                "Follow-ups per thread",
                "Automatic nudges before a thread waits for you",
                followups,
                false,
            ))
        });
        if compact {
            return div()
                .flex()
                .flex_col()
                .gap(px(20.0))
                .child(identity)
                .children(character)
                .child(purpose)
                .children(repositories)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(LABEL_GAP))
                        .child(toggle)
                        .children(advanced),
                );
        }

        let machine = self
            .intern_machine_rows(cx)
            .into_iter()
            .find(|row| row.active)
            .map(|row| row.label);
        let project = if cloud {
            self.intern_cloud_project(cx)
                .map(|project| cloud_project_name(&project))
        } else {
            let choices = self.intern_repo_choices(cx);
            selected.first().map(|first| {
                let name = choices
                    .into_iter()
                    .find(|c| c.space_id == first.space_id && c.device_id == first.device_id)
                    .map_or_else(|| "Removed project".to_owned(), |c| c.name);
                match selected.len() {
                    1 => name,
                    count => format!("{name} +{}", count - 1),
                }
            })
        };
        let machines = self.intern_dropdown(
            FormMenu::Machine,
            (
                if cloud { icons::CLOUD } else { icons::MONITOR },
                machine
                    .clone()
                    .unwrap_or_else(|| "Choose a computer".to_owned()),
                machine.is_none(),
            ),
            &theme,
            cx,
        );
        let projects = self.intern_dropdown(
            FormMenu::Projects,
            (
                icons::FOLDER,
                project
                    .clone()
                    .unwrap_or_else(|| "Choose a project".to_owned()),
                project.is_none(),
            ),
            &theme,
            cx,
        );
        let templates =
            (!editing).then(|| self.intern_template_picker(selected_template, &theme, cx));
        // The model Create uses, and why it can't when it can't.
        let model = self.intern_model_picker(cx);
        let refusal = self.new_intern_model_refusal(cx).map(|why| {
            div()
                .id("intern-model-refusal")
                .text_size(crate::typography::ui_rems(11.5))
                .text_color(theme.danger)
                .child(SensitiveText::new(why))
        });
        let column = || {
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .map(|d| if wide { d.flex_1().min_w_0() } else { d })
        };
        // Who it is on the left; where and how it runs on the right.
        div()
            .flex()
            .gap(px(if wide { 24.0 } else { 12.0 }))
            .when(!wide, |d| d.flex_col())
            .child(
                column()
                    .child(identity)
                    .children(character)
                    .child(purpose)
                    .children(templates),
            )
            .child(
                column()
                    .child(div().flex().gap(px(12.0)).child(machines).child(projects))
                    .children(model.map(|picker| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(look::note("Model"))
                            .child(picker)
                            .children(refusal)
                    }))
                    .children(advanced.map(|rows| look::card(vec![rows.into_any_element()]))),
            )
    }

    /// One-click starter templates shown above Name/Purpose on New Intern.
    fn intern_template_picker(
        &self,
        selected_id: Option<&'static str>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut grid = div().flex().flex_col().gap(px(8.0));
        for pair in intern_templates::STARTER_TEMPLATES.chunks(2) {
            let mut row = div().flex().gap(px(8.0));
            for template in pair {
                let template_id = template.id;
                let active = selected_id == Some(template_id);
                let face = InternFace::mascot(template.avatar());
                row = row.child(
                    div()
                        .id(SharedString::from(format!("intern-template-{template_id}")))
                        .role(gpui::Role::Button)
                        .aria_label(SharedString::from(template.label))
                        .tip(template.tagline)
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(9.0))
                        .border_1()
                        .cursor_pointer()
                        .when(active, |d| {
                            d.border_color(theme.border_strong).bg(theme.element_active)
                        })
                        .when(!active, |d| {
                            d.border_color(look::hairline())
                                .bg(theme.element_hover)
                                .hover(|d| d.bg(theme.element_active))
                        })
                        .child(intern_mascot(&face, 22.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(look::text())
                                        .truncate()
                                        .child(template.label),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(look::muted())
                                        .truncate()
                                        .child(template.suggested_schedule),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.apply_intern_template(template_id, cx)
                        })),
                );
            }
            grid = grid.child(row);
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(look::muted())
                    .child("Start from a template"),
            )
            .child(grid)
    }

    /// Pre-fill the New Intern draft with a starter template.
    fn apply_intern_template(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let Some(template) = intern_templates::find(id) else {
            return;
        };
        let Some(form) = self.intern_ui.page.as_mut() else {
            return;
        };
        if form.intern.is_some() {
            return;
        }
        if let Some(name_input) = form.inputs.first().cloned() {
            name_input.update(cx, |input, cx| input.set_text(template.name, cx));
        }
        if let Some(purpose_input) = form.inputs.get(1).cloned() {
            purpose_input.update(cx, |input, cx| input.set_text(template.purpose, cx));
        }
        form.avatar = template.avatar();
        form.image = None;
        form.template_id = Some(template.id);
        cx.notify();
    }

    /// Unfold one part of the form, or fold it when it is already open.
    fn toggle_intern_section(&mut self, section: Section, cx: &mut Context<Self>) {
        if let Some(form) = self.intern_ui.page.as_mut() {
            form.open = (form.open != Some(section)).then_some(section);
        }
        cx.notify();
    }

    /// The new Intern's face; pressing it unfolds the characters.
    fn intern_character_button(
        &self,
        face: &InternFace,
        open: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("intern-character")
            .role(gpui::Role::Button)
            .aria_label("Change character")
            .aria_expanded(open)
            .tip("Change character")
            .tab_index(0)
            .relative()
            .flex_none()
            .size(px(look::CONTROL_HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(look::RADIUS))
            .border_1()
            .border_color(look::hairline())
            .bg(theme.element_hover)
            .cursor_pointer()
            .hover(|d| d.bg(theme.element_active))
            .child(intern_mascot(face, 32.0))
            .child(
                div()
                    .absolute()
                    .right(px(-5.0))
                    .bottom(px(-5.0))
                    .size(px(18.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(look::hairline())
                    .bg(look::surface())
                    .child(icon(icons::PEN).size(px(10.0)).text_color(look::muted())),
            )
            .on_click(
                cx.listener(|this, _, _, cx| this.toggle_intern_section(Section::Character, cx)),
            )
            .into_any_element()
    }

    pub(super) fn render_new_intern_dialog(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.intern_ui.page.is_none() {
            self.intern_ui.page = Some(self.build_intern_form(None, Kind::Config, false, cx));
        }
        let theme = Theme::of(cx).for_popup();
        let saving = self.intern_ui.pending;
        let page_scroll = self.intern_ui.page.as_ref().map(|f| f.page_scroll.clone());
        let refused = self.intern_ui.page.as_ref().and_then(|f| f.refused.clone());
        let fields = self.intern_form_fields(false, window, cx);
        let header = div()
            .flex()
            .items_start()
            .gap(px(16.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(20.0))
                            .line_height(px(26.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(look::text())
                            .child("New Intern"),
                    )
                    .child(look::note("An agent that looks after your projects.")),
            )
            .child(
                look::close_button("intern-cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.leave_intern_page(cx))),
            );
        let submit = look::primary(
            "intern-save",
            if saving {
                "Creating…"
            } else {
                "Create Intern"
            },
            !saving,
            None,
        )
        .on_click(cx.listener(|this, _, _, cx| this.submit_intern_form(false, cx)));
        let width = intern_dialog_width(viewport.width);
        let card = look::dialog_card(f32::from(width))
            .id("intern-page")
            .debug_selector(|| "intern-page".into())
            .role(gpui::Role::Dialog)
            .aria_label("New Intern")
            .p(px(24.0))
            .gap(px(20.0))
            .child(header)
            .child(
                div()
                    .id("intern-page-body")
                    .max_h((viewport.height - px(240.0)).max(px(100.0)))
                    .overflow_y_scroll()
                    .when_some(page_scroll, |d, scroll| d.track_scroll(&scroll))
                    .child(fields),
            )
            .children(refused.map(|why| {
                div()
                    .id("intern-create-refused")
                    .debug_selector(|| "intern-create-refused".into())
                    .role(gpui::Role::Alert)
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.danger)
                    .child(SensitiveText::new(why))
            }))
            .child(submit)
            .into_any_element();
        popover::modal_glass("new-intern-dialog", viewport, card, 14.0)
    }

    /// Editing lives in the right panel, beside the conversation it configures.
    pub(super) fn render_intern_editor(
        &mut self,
        intern: &Intern,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let saving = self.intern_ui.pending;
        let fields = self.intern_form_fields(true, window, cx);
        let manage = self.intern_manage(intern, &theme, cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("intern-editor-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(18.0))
                    .py(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(22.0))
                    .child(fields)
                    .child(manage),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .p(px(10.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        widgets::text_action(&theme, ActionTone::Quiet, "Cancel")
                            .id("intern-editor-cancel")
                            .role(gpui::Role::Button)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.intern_ui.page = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        popover::btn_primary(
                            &theme,
                            if saving { "Saving…" } else { "Save changes" },
                        )
                        .id("intern-editor-save")
                        .role(gpui::Role::Button)
                        .when(saving, |d| d.opacity(0.6))
                        .on_click(cx.listener(|this, _, _, cx| this.submit_intern_form(false, cx))),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_intern_dialog(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let saving = self.intern_ui.pending;
        let form = self.intern_ui.dialog.as_mut()?;
        if std::mem::take(&mut form.focus_pending)
            && let Some(input) = form.inputs.first()
        {
            window.focus(&input.focus_handle(cx), cx);
        }
        let inputs = form.inputs.clone();
        let (title, submit, width): (String, &str, f32) = match &form.kind {
            Kind::File(file) if file.version == 0 => ("New file".into(), "Save", 560.0),
            Kind::File(file) => (file.path.clone(), "Save", 560.0),
            Kind::Folder(_) => ("New folder".into(), "Create folder", 420.0),
            Kind::Move { path, .. } => (format!("Rename or move {path}"), "Move", 460.0),
            Kind::Delete { path, folder, .. } if *folder => (
                format!("Delete {path} and everything in it?"),
                "Delete",
                460.0,
            ),
            Kind::Delete { path, .. } => (format!("Delete {path}?"), "Delete", 420.0),
            Kind::Decision(_) => ("Answer".into(), "Send answer", 420.0),
            Kind::Thread(Some(_)) => ("Message thread".into(), "Send", 420.0),
            Kind::Thread(None) => ("New thread".into(), "Start thread", 460.0),
            Kind::Config => (String::new(), "", 0.0),
        };
        let destructive = matches!(form.kind, Kind::Delete { .. });
        let question = match &form.kind {
            Kind::Decision(decision) => Some(decision.question.clone()),
            _ => None,
        };
        let mut body = div().mt(px(14.0)).flex().flex_col().gap(px(12.0));
        body = match &form.kind {
            Kind::File(file) if file.version == 0 => body
                .child(labelled(&theme, "Path", inputs[0].clone(), 36.0, cx))
                .child(labelled(&theme, "Content", inputs[1].clone(), 260.0, cx)),
            Kind::File(file) => body
                .children(
                    zuse_protocol::presentation::intern_files::reserved_about(&file.path)
                        .map(|about| hint(&theme, about)),
                )
                .child(text_box(inputs[0].clone(), 300.0, cx)),
            Kind::Folder(_) => body
                .child(hint(&theme, "Folders hold documents the coordinator and threads open when they need them."))
                .child(labelled(&theme, "Path", inputs[0].clone(), 36.0, cx)),
            Kind::Move { folder, .. } => body
                .child(hint(
                    &theme,
                    if *folder {
                        "Everything inside moves with it. Version history stays with each file's old path."
                    } else {
                        "Version history stays with the old path."
                    },
                ))
                .child(labelled(&theme, "New path", inputs[0].clone(), 36.0, cx)),
            Kind::Delete {
                path,
                files,
                folders,
                ..
            } => {
                let mut scope = div().flex().flex_col().gap(px(4.0)).child(hint(
                    &theme,
                    "Version history keeps every version, so you can restore files later.",
                ));
                if !files.is_empty() || !folders.is_empty() {
                    let count = |n: usize, one: &str, many: &str| {
                        format!("{n} {}", if n == 1 { one } else { many })
                    };
                    scope = scope.child(
                        div()
                            .pt(px(6.0))
                            .text_size(crate::typography::ui_rems(12.0))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "{}{} inside {path}:",
                                count(files.len(), "file", "files"),
                                if folders.is_empty() {
                                    String::new()
                                } else {
                                    format!(" and {}", count(folders.len(), "folder", "folders"))
                                }
                            )),
                    );
                    let names: Vec<String> = files
                        .iter()
                        .map(|f| f.path.clone())
                        .chain(folders.iter().map(|f| format!("{f}/")))
                        .collect();
                    for name in names.iter().take(8) {
                        scope = scope.child(
                            div()
                                .pl(px(10.0))
                                .text_size(crate::typography::ui_rems(11.5))
                                .text_color(theme.text)
                                .child(SensitiveText::new(name[path.len() + 1..].to_owned())),
                        );
                    }
                    if names.len() > 8 {
                        scope = scope.child(hint(&theme, format!("and {} more", names.len() - 8)));
                    }
                }
                body.child(scope)
            }
            Kind::Thread(None) => body
                .child(labelled(&theme, "Task", inputs[0].clone(), 84.0, cx))
                .child(labelled(&theme, "Start from", inputs[1].clone(), 36.0, cx)),
            _ => body.child(text_box(inputs[0].clone(), 84.0, cx)),
        };
        let projects = matches!(form.kind, Kind::Thread(None)) && form.repositories.len() > 1;
        if projects {
            let state_entity = self
                .computers
                .client_of(&self.intern_ui.computer)
                .unwrap_or_else(|| self.state.clone());
            let state = state_entity.read(cx);
            let names: Vec<(String, String)> = form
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
                .collect();
            let current = form.space.clone().or_else(|| {
                form.repositories
                    .iter()
                    .find(|r| r.device_id == form.worker_device)
                    .map(|r| r.space_id.clone())
            });
            let mut chips = div().flex().flex_wrap().gap(px(4.0));
            for (id, name) in names {
                let active = current.as_ref() == Some(&id);
                chips = chips.child(
                    chip(format!("intern-thread-space-{id}"), name, active, &theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(form) = this.intern_ui.dialog.as_mut() {
                                form.space = Some(id.clone());
                            }
                            cx.notify();
                        }),
                    ),
                );
            }
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(widgets::field_label(&theme, "Project"))
                    .child(chips),
            );
        }
        let card = popover::dialog_card(&theme)
            .id("intern-dialog-card")
            .role(gpui::Role::Dialog)
            .aria_label(SharedString::from(title.clone()))
            .w(px(width))
            .child(popover::dialog_title(&theme, &title))
            .when_some(question, |d, question| {
                d.child(
                    div()
                        .mt(px(6.0))
                        .child(popover::dialog_body(&theme, question)),
                )
            })
            .child(body)
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        widgets::text_action(&theme, ActionTone::Quiet, "Cancel")
                            .id("intern-dialog-cancel")
                            .role(gpui::Role::Button)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.intern_ui.dialog = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        if destructive {
                            popover::btn_danger(&theme, submit)
                        } else {
                            popover::btn_primary(&theme, submit)
                        }
                        .id("intern-dialog-save")
                        .role(gpui::Role::Button)
                        .when(saving, |d| d.opacity(0.6))
                        .on_click(cx.listener(|this, _, _, cx| this.submit_intern_form(true, cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("intern-dialog", viewport, card))
    }
}

#[cfg(test)]
impl Shell {
    /// New Intern filled in to run on Cloud, on an agent this workspace has.
    pub(super) fn fill_cloud_intern_for_test(&mut self, name: &str, cx: &mut Context<Self>) {
        self.open_new_intern(cx);
        let page = self.intern_ui.page.as_mut().expect("the New Intern page");
        page.cloud = true;
        page.cloud_project = Some(serde_json::json!({"projectId": "p", "canCreate": true}));
        page.inputs[0].update(cx, |input, cx| input.set_text(name, cx));
        crate::settings::update(crate::settings::SavePolicy::Debounced, cx, |settings| {
            settings.default_model = Some(zuse_protocol::presentation::DefaultModelSelection {
                provider: zuse_protocol::HarnessId::Codex,
                model: "gpt-6.1-sol".into(),
                label: "gpt-6.1-sol".into(),
                model_options: Default::default(),
            });
        });
        let pickers = self.chat(cx).composer().read(cx).pickers().clone();
        pickers.update(cx, |pickers, cx| {
            // Read for this account first, so nothing replaces the offers.
            pickers.prepare_cloud_intern(cx);
            pickers.seed_cloud_offers_for_test(serde_json::json!([{
                "id": "codex:c1", "agent": "codex", "name": "Codex",
                "payer": {"kind": "connection", "connectionId": "c1", "owner": "personal"},
                "models": [{"id": "gpt-6.1-sol", "label": "GPT-6.1 Sol"}],
                "defaultModel": "gpt-6.1-sol"
            }]));
        });
    }
}

/// The New Intern page driven the way a person fills it in, for the
/// desktop release gate (`super::release_gate`).
#[cfg(all(test, feature = "release-gate"))]
impl Shell {
    /// Type the name and what it should do.
    pub(super) fn gate_fill_intern(&mut self, name: &str, purpose: &str, cx: &mut Context<Self>) {
        let Some(form) = self.intern_ui.page.as_ref() else {
            return;
        };
        for (input, text) in form.inputs.iter().zip([name, purpose]) {
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
    }
    /// Runs on → Cloud.
    pub(super) fn gate_intern_runs_on_cloud(&mut self, cx: &mut Context<Self>) {
        self.pick_for_intern(Pick::Cloud, cx);
    }
    /// The project row `project_id` in the Cloud project menu.
    pub(super) fn gate_intern_project(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.open_intern_dropdown(FormMenu::Projects, cx);
        let rows = self.intern_cloud_project_rows(cx);
        let listed: Vec<String> = rows.iter().map(|row| row.label.clone()).collect();
        let row = rows
            .into_iter()
            .find(|row| row.id == format!("intern-cloud-project-{project_id}"))
            .ok_or_else(|| format!("the Cloud project menu lists {listed:?}, not {project_id}"))?;
        if !row.enabled {
            return Err(format!("the Cloud project row {} is disabled", row.label));
        }
        self.pick_for_intern(row.pick, cx);
        Ok(())
    }
    /// Press Create Intern.
    pub(super) fn gate_create_intern(&mut self, cx: &mut Context<Self>) {
        self.submit_intern_form(false, cx);
    }
    /// The draft's id: the Intern Create makes has it.
    pub(super) fn gate_intern_draft_id(&self) -> Option<String> {
        self.intern_ui.page.as_ref().map(|form| form.id.clone())
    }
    /// What the page shows: where it runs, the project, the coordinator's
    /// model in Advanced, and whether Create is in flight.
    pub(super) fn gate_intern_page(&self, cx: &App) -> String {
        let Some(form) = self.intern_ui.page.as_ref() else {
            return format!("no New Intern page (route {:?})", self.route);
        };
        format!(
            "runs on {}, project {:?}, model \"{}\", {}",
            if form.cloud { "Cloud" } else { "a computer" },
            self.intern_cloud_project(cx)
                .map(|project| cloud_project_name(&project)),
            self.intern_model_label(None, cx),
            if self.intern_ui.pending {
                "creating…"
            } else {
                "idle"
            },
        )
    }
    /// Why the server refused Create, as the dialog says it.
    pub(super) fn gate_intern_refused(&self) -> Option<SharedString> {
        self.intern_ui.page.as_ref()?.refused.clone()
    }
    /// Whether an Intern command is in flight.
    pub(super) fn gate_intern_pending(&self) -> bool {
        self.intern_ui.pending
    }
    /// What a cloud Intern's coordinator would launch on, or why it can't:
    /// the same answer Create gets.
    pub(super) fn gate_intern_launch(&self, cx: &App) -> Result<String, String> {
        self.chat(cx)
            .composer()
            .read(cx)
            .pickers()
            .read(cx)
            .cloud_intern_choice(self.cloud_intern_pick(cx).as_ref())
            .map(|choice| format!("{} · {}", String::from(choice.agent), choice.model))
    }
    /// Delete Intern `id` from its panel's Delete confirmation.
    pub(super) fn gate_delete_intern(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(intern) = self
            .state
            .read(cx)
            .interns
            .iter()
            .find(|z| z.id == id)
            .cloned()
        else {
            return false;
        };
        self.send_intern_command(
            intern.id,
            Some(intern.revision),
            InternAction::Delete,
            InternAfter::LeavePage,
            cx,
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::presentation::DefaultModelSelection;

    fn chosen(provider: zuse_protocol::HarnessId, model: &str) -> Option<DefaultModelSelection> {
        Some(DefaultModelSelection {
            provider,
            model: model.into(),
            label: model.into(),
            model_options: Default::default(),
        })
    }

    /// The New Intern form names the model Create uses. A chosen model this
    /// workspace cannot run stays named, with the reason under it, and
    /// Create starts nothing: never an Intern on another model.
    /// Pick a model in New Intern's Model field.
    fn pick(
        shell: &mut Shell,
        harness: zuse_protocol::HarnessId,
        model: &str,
        cx: &mut Context<Shell>,
    ) {
        shell.intern_model_picker(cx).expect("the Model field");
        let config = zuse_protocol::ChatConfig {
            harness,
            model: Some(model.into()),
            reasoning: None,
            model_options: Default::default(),
            sandbox: Default::default(),
            plan: false,
        };
        shell.intern_model_picked(&crate::pickers::AutomationModelPicked(config), cx);
    }

    #[gpui::test]
    fn a_new_cloud_intern_shows_its_model_and_never_starts_on_another(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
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
            let mut settings = crate::settings::UiSettings::default();
            settings.experimental_interns.insert("device:local".into());
            settings.default_model = chosen(zuse_protocol::HarnessId::Codex, "gpt-6.1-sol");
            crate::settings::init(settings, dir.path(), cx);
        });
        let shell = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.local_device_id = Some("local".into());
                state
            });
            Shell::new(
                state,
                crate::state::EngineBootConfig {
                    target: None,
                    data_dir: dir.path().into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: zuse_protocol::HarnessId::Mock,
                },
                cx,
            )
        });
        shell
            .update(cx, |shell, _, cx| {
                shell.open_new_intern(cx);
                let page = shell.intern_ui.page.as_mut().expect("the New Intern page");
                page.cloud = true;
                page.cloud_project = Some(serde_json::json!({"projectId":"p","canCreate":true}));
                page.inputs[0].update(cx, |input, cx| input.set_text("Release", cx));
                // Only Codex is connected in this workspace.
                let pickers = shell.chat(cx).composer().read(cx).pickers().clone();
                pickers.update(cx, |pickers, _| {
                    pickers.seed_cloud_offers_for_test(serde_json::json!([{
                        "id":"codex:c1","agent":"codex","name":"Codex",
                        "payer":{"kind":"connection","connectionId":"c1","owner":"personal"},
                        "models":[
                            {"id":"gpt-6.1-sol","label":"GPT-6.1 Sol"},
                            {"id":"gpt-6.3-astra","label":"GPT-6.3 Astra"}
                        ],
                        "defaultModel":"gpt-6.3-astra"
                    }]));
                });
                // The chosen model, not the workspace's own default.
                let shown = shell.intern_model_label(None, cx);
                assert!(shown.contains("Codex") && shown.contains("6.1"), "{shown}");
                assert_eq!(shell.new_intern_model_refusal(cx), None);

                crate::settings::update(crate::settings::SavePolicy::Debounced, cx, |settings| {
                    settings.default_model =
                        chosen(zuse_protocol::HarnessId::ClaudeCode, "claude-opus-5");
                });
                let shown = shell.intern_model_label(None, cx);
                assert!(
                    shown.contains("Claude"),
                    "the chosen model stays named: {shown}"
                );
                assert_eq!(
                    shell.new_intern_model_refusal(cx).as_deref(),
                    Some("Connect Claude for this workspace to run this Intern on Cloud.")
                );
                // A model picked in the dialog is the one Create asks for.
                pick(shell, zuse_protocol::HarnessId::Codex, "gpt-6.3-astra", cx);
                assert_eq!(shell.new_intern_model_refusal(cx), None);
                let created = shell.new_intern_coordinator(true, cx);
                assert_eq!(created.harness, "codex");
                assert_eq!(created.model.as_deref(), Some("gpt-6.3-astra"));

                // A computer offers other models: back to the default there,
                // and a pick for it counts on it.
                shell.pick_for_intern(Pick::Device("local".into()), cx);
                assert_eq!(
                    shell.new_intern_coordinator(false, cx).model.as_deref(),
                    Some("claude-opus-5")
                );
                pick(shell, zuse_protocol::HarnessId::Codex, "gpt-6.1-sol", cx);
                assert_eq!(
                    shell.new_intern_coordinator(false, cx).model.as_deref(),
                    Some("gpt-6.1-sol")
                );
                shell.pick_for_intern(Pick::Cloud, cx);

                shell.submit_intern_form(false, cx);
                assert!(shell.intern_ui.retry.is_none(), "Create sent nothing");
                assert!(!shell.intern_ui.pending);
                assert!(shell.intern_ui.page.is_some(), "the form stays open");
            })
            .unwrap();
    }
}

//! Zapper creation is a route-backed dialog. Settings stay in the inspector.
use super::zapper_avatar::ZapperFace;
use super::zappers::{zapper_avatar, zapper_mascot};
use super::*;
use crate::settings::plugins::catalog_ui;
use crate::settings::widgets::{self, ActionTone};
use zuse_protocol::presentation::zapper_files::folder_confirmation;
use zuse_protocol::presentation::zapper_mascots;
use zuse_protocol::zappers::*;

#[derive(Clone)]
pub(super) enum Kind {
    Config,
    File(ZapperFile),
    /// A new folder; the path the field starts with.
    Folder(String),
    /// Rename or move a file or folder; `files` is everything under a folder
    /// at the version Drive showed.
    Move {
        path: String,
        folder: bool,
        version: u32,
        files: Vec<ZapperFileVersion>,
    },
    /// Confirm deleting a file or folder, naming everything it removes.
    Delete {
        path: String,
        folder: bool,
        version: u32,
        files: Vec<ZapperFileVersion>,
        folders: Vec<String>,
    },
    Thread(Option<String>),
    Decision(ZapperDecision),
}

/// The move or delete dialog for a Drive row, with what it acts on as shown.
pub(super) fn file_action(
    row: &zuse_protocol::presentation::zapper_files::FileRow,
    files: &[ZapperFile],
    folders: &[String],
    delete: bool,
) -> Kind {
    use zuse_protocol::presentation::zapper_files::{files_under, folders_under};
    let (path, folder, version) = (row.path.clone(), row.folder, row.version.unwrap_or(0));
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

pub(super) struct Form {
    pub(super) id: String,
    zapper: Option<Zapper>,
    kind: Kind,
    inputs: Vec<Entity<ComposerInput>>,
    repositories: Vec<ZapperRepository>,
    /// The project a new thread starts in, when the Zapper has several.
    space: Option<String>,
    home: String,
    cloud: bool,
    cloud_project: Option<serde_json::Value>,
    worker_device: String,
    avatar: ZapperAvatar,
    /// The user's own picture as a `data:` URL; shown instead of `avatar`.
    pub(super) image: Option<String>,
    /// Projects that existed when "Add" was pressed; a new one is switched on.
    known_spaces: Option<Vec<String>>,
    /// Filters the repository list on New Zapper and the Zapper editor.
    repo_search: Option<Entity<ComposerInput>>,
    /// Keyboard highlight in the filtered repository list.
    repo_active: Option<usize>,
    repo_scroll: gpui::ScrollHandle,
    page_scroll: gpui::ScrollHandle,
    character_open: bool,
    projects_open: bool,
    advanced_open: bool,
    max_workers: u32,
    max_followups: u32,
    weekly_review: bool,
    collaborators: Vec<String>,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl Form {
    fn target(&self) -> Option<String> {
        self.zapper.as_ref().map(|z| z.id.clone())
    }
}

/// What a successful command does to the surface that sent it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ZapperAfter {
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

fn fields(kind: &Kind, zapper: Option<&Zapper>) -> Vec<(&'static str, String, Lines)> {
    match kind {
        Kind::Config => vec![
            (
                if zapper.is_some() {
                    "Name"
                } else {
                    "Zapper name"
                },
                zapper.map(|z| z.config.name.clone()).unwrap_or_default(),
                Lines::Single,
            ),
            (
                if zapper.is_some() {
                    PURPOSE_HINT
                } else {
                    "What should I take care of? You can also tell me in chat."
                },
                zapper.map(|z| z.config.purpose.clone()).unwrap_or_default(),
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

/// Space between a field's label and its control, everywhere on the form.
const LABEL_GAP: f32 = 8.0;
const PURPOSE_HINT: &str = "Leave blank and it will ask you after it starts.";
/// Compact one-line repository rows; the list shows about seven before it
/// scrolls, the last one cut in half as a hint.
const REPO_ROW_HEIGHT: f32 = 30.0;
const REPO_LIST_HEIGHT: f32 = 4.0 + 7.5 * (REPO_ROW_HEIGHT + 1.0);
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
fn toggle_repository(selected: &mut Vec<ZapperRepository>, choice: &RepoChoice) -> bool {
    if selected.iter().any(|r| r.space_id == choice.space_id) {
        selected.retain(|r| r.space_id != choice.space_id);
        false
    } else {
        selected.push(ZapperRepository {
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

impl Shell {
    /// On the New Zapper page.
    pub(super) fn creating_zapper(&self) -> bool {
        matches!(self.route, Route::Zapper)
    }

    /// Whether the right panel is editing the selected Zapper.
    pub(super) fn zapper_editor_open(&self, cx: &App) -> bool {
        matches!(self.route, Route::Chat)
            && self.selected_zapper(cx).is_some_and(|zapper| {
                self.zapper_ui
                    .page
                    .as_ref()
                    .and_then(|page| page.target())
                    .is_some_and(|target| target == zapper.id)
            })
    }

    pub(super) fn open_zapper_editor(&mut self, zapper: Zapper, cx: &mut Context<Self>) {
        if !self.state.read(cx).zappers_enabled(cx) {
            return;
        }
        self.zapper_ui.panel_chat = self.front_source(cx).read(cx).selected_chat.clone();
        self.zapper_ui.page = Some(self.build_zapper_form(Some(zapper), Kind::Config, false, cx));
        cx.notify();
    }

    fn build_zapper_form(
        &mut self,
        zapper: Option<Zapper>,
        kind: Kind,
        dialog: bool,
        cx: &mut Context<Self>,
    ) -> Form {
        let state = self.zapper_state(cx).read(cx);
        let home = zapper
            .as_ref()
            .map(|z| z.config.home_device_id.clone())
            .or_else(|| state.local_device_id.clone())
            .unwrap_or_default();
        let repositories = zapper
            .as_ref()
            .map(|z| z.config.repositories.clone())
            .unwrap_or_else(|| {
                state
                    .selected_space_row()
                    .map(|s| {
                        vec![ZapperRepository {
                            device_id: s.device_id.clone(),
                            space_id: s.id.clone(),
                        }]
                    })
                    .unwrap_or_default()
            });
        let worker_device = zapper
            .as_ref()
            .map(|z| z.config.worker_device_id.clone())
            .unwrap_or_else(|| home.clone());
        let id = zapper
            .as_ref()
            .map(|z| z.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let face = zapper
            .as_ref()
            .map(zapper_avatar)
            .unwrap_or_else(|| ZapperFace::mascot(zapper_mascots::default_avatar(&id)));
        let (avatar, image) = (face.avatar, face.image.map(String::from));
        let mut subscriptions = vec![];
        let inputs = fields(&kind, zapper.as_ref())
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
                        ComposerInputEvent::Submitted => this.submit_zapper_form(dialog, cx),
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
                        if let Some(form) = this.zapper_ui.page.as_mut() {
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
        let (max_workers, max_followups) = zapper
            .as_ref()
            .map(|z| (z.config.max_concurrent_workers, z.config.max_followups))
            .unwrap_or((zuse_protocol::zappers::DEFAULT_MAX_CONCURRENT_WORKERS, 3));
        let cloud = zapper.as_ref().is_some_and(|z| {
            self.state
                .read(cx)
                .cloud_zapper_workspaces
                .contains_key(&z.id)
        });
        Form {
            weekly_review: zapper.as_ref().is_some_and(|z| z.config.weekly_review),
            collaborators: zapper
                .as_ref()
                .map(|z| z.config.collaborators.clone())
                .unwrap_or_default(),
            id,
            zapper,
            kind,
            inputs,
            repositories,
            space: None,
            home,
            cloud,
            cloud_project: None,
            worker_device,
            avatar,
            image,
            known_spaces: None,
            repo_search,
            repo_active: None,
            repo_scroll: gpui::ScrollHandle::new(),
            page_scroll: gpui::ScrollHandle::new(),
            character_open: false,
            projects_open: false,
            advanced_open: false,
            max_workers,
            max_followups,
            focus_pending: true,
            _subscriptions: subscriptions,
        }
    }

    /// Visual fixture hook: open New Zapper.
    pub fn fixture_open_new_zapper(&mut self, cx: &mut Context<Self>) {
        self.open_new_zapper(cx);
    }

    /// Visual fixture hook: type into the repository search.
    pub fn fixture_search_repositories(&mut self, query: &str, cx: &mut Context<Self>) -> bool {
        let Some(form) = self.zapper_ui.page.as_mut() else {
            return false;
        };
        let Some(input) = form.repo_search.clone() else {
            return false;
        };
        form.projects_open = true;
        input.update(cx, |input, cx| input.set_text(query, cx));
        true
    }

    /// Visual fixture hook: scroll New Zapper to its end.
    pub fn fixture_scroll_zapper_page(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.zapper_ui.page.as_ref() {
            form.page_scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    /// Visual fixture hook: expand Advanced.
    pub fn fixture_open_advanced(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(form) = self.zapper_ui.page.as_mut() else {
            return false;
        };
        form.projects_open = false;
        form.advanced_open = true;
        cx.notify();
        true
    }

    pub(super) fn open_new_zapper(&mut self, cx: &mut Context<Self>) {
        if !self.state.read(cx).zappers_enabled(cx) {
            return;
        }
        self.nav.push(NavEntry::NewZapper);
        self.show_new_zapper(cx);
    }

    /// Land on New Zapper, keeping a draft the user walked away from.
    pub(super) fn show_new_zapper(&mut self, cx: &mut Context<Self>) {
        if !self.state.read(cx).zappers_enabled(cx) {
            return;
        }
        match self.zapper_ui.page.as_mut() {
            Some(page) if page.target().is_none() => page.focus_pending = true,
            _ => self.zapper_ui.page = Some(self.build_zapper_form(None, Kind::Config, false, cx)),
        }
        self.zapper_ui.dialog = None;
        self.set_voice_stage_open(false, cx);
        self.set_route(Route::Zapper, cx);
        cx.notify();
    }

    /// Discard the page and return to wherever it was opened from.
    pub(super) fn leave_zapper_page(&mut self, cx: &mut Context<Self>) {
        self.zapper_ui.page = None;
        if !matches!(self.route, Route::Zapper) {
            return;
        }
        if self.nav.can_back() {
            self.navigate_back(cx);
        } else {
            self.apply_nav(NavEntry::Chat(String::new()), cx);
        }
    }

    pub(super) fn open_zapper_dialog(
        &mut self,
        zapper: Zapper,
        kind: Kind,
        cx: &mut Context<Self>,
    ) {
        if !self.state.read(cx).zappers_enabled(cx) {
            return;
        }
        self.zapper_ui.dialog = Some(self.build_zapper_form(Some(zapper), kind, true, cx));
        cx.notify();
    }

    fn zapper_default_model(&self, cx: &App) -> ZapperModel {
        let chosen = crate::settings::default_model(cx).map(|preferred| ZapperModel {
            harness: String::from(preferred.provider.clone()),
            model: Some(preferred.model.clone()),
            model_options: Some(preferred.model_options.clone()),
        });
        chosen
            .or_else(|| {
                let config = self
                    .zapper_state(cx)
                    .read(cx)
                    .selected_chat_row()?
                    .config
                    .clone()?;
                Some(ZapperModel {
                    harness: String::from(config.harness),
                    model: config.model,
                    model_options: Some(zuse_providers::claude::connection_options(
                        &config.model_options,
                    )),
                })
            })
            .unwrap_or_else(|| ZapperModel {
                harness: "claude-code".into(),
                model: None,
                model_options: Default::default(),
            })
    }

    pub(super) fn zapper_thread_model(&self, zapper: &Zapper, cx: &App) -> ZapperModel {
        self.zapper_state(cx)
            .read(cx)
            .chats
            .iter()
            .find(|c| c.id == zapper.coordinator_chat_id)
            .and_then(|c| c.config.clone())
            .map(|config| ZapperModel {
                harness: String::from(config.harness),
                model: config.model,
                model_options: Some(zuse_providers::claude::connection_options(
                    &config.model_options,
                )),
            })
            .unwrap_or_else(|| zapper.config.coordinator_model.clone())
    }

    pub(super) fn submit_zapper_form(&mut self, dialog: bool, cx: &mut Context<Self>) {
        let form = if dialog {
            self.zapper_ui.dialog.as_ref()
        } else {
            self.zapper_ui.page.as_ref()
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
        let latest = form.zapper.as_ref().and_then(|zapper| {
            self.zapper_state(cx)
                .read(cx)
                .zappers
                .iter()
                .find(|z| z.id == zapper.id)
                .cloned()
        });
        if form.zapper.is_some() && latest.is_none() {
            error(self, "This Zapper no longer exists", cx);
            return;
        }
        let revision = latest.as_ref().map(|z| z.revision);
        let folder_ids = form.zapper.as_ref().and_then(|z| z.folder_ids.as_ref());
        let mut after = if dialog {
            ZapperAfter::CloseDialog
        } else {
            ZapperAfter::LeavePage
        };
        let action = match &form.kind {
            Kind::Config => {
                let name = values[0].trim().to_owned();
                if name.is_empty() {
                    error(self, "Give this Zapper a name", cx);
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
                    Some(zapper) => ZapperAction::Configure {
                        config: ZapperConfig {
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
                            collaborators: form.collaborators.clone(),
                            ..zapper.config
                        },
                    },
                    None => {
                        after = ZapperAfter::Created;
                        ZapperAction::Create {
                            config: ZapperConfig {
                                weekly_review: form.weekly_review,
                                collaborators: vec![],
                                name,
                                purpose,
                                home_device_id,
                                repositories,
                                // The coordinator's composer changes this later.
                                coordinator_model: self.zapper_default_model(cx),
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
                ZapperAction::WriteFile {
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
                ZapperAction::CreateFolder { path }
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
                    ZapperAction::MoveFolder {
                        path: path.clone(),
                        to,
                        files: folder_confirmation(files, path, &[], folder_ids),
                    }
                } else {
                    ZapperAction::MoveFile {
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
                    ZapperAction::DeleteFolder {
                        path: path.clone(),
                        files: folder_confirmation(files, path, folders, folder_ids),
                    }
                } else {
                    ZapperAction::DeleteFile {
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
                ZapperAction::Decide { decision }
            }
            Kind::Thread(Some(chat_id)) => {
                let text = values[0].trim().to_owned();
                if text.is_empty() {
                    error(self, "Write a message first", cx);
                    return;
                }
                ZapperAction::MessageWorker {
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
                    error(self, "Add a repository to this Zapper first", cx);
                    return;
                };
                let zapper = latest.as_ref().or(form.zapper.as_ref()).unwrap();
                let base = values[1].trim();
                ZapperAction::Delegate {
                    issue_id: None,
                    worker: ZapperWorker {
                        chat_id: String::new(),
                        device_id: repository.device_id.clone(),
                        space_id: repository.space_id.clone(),
                        objective,
                        followups: 0,
                        queue_position: None,
                    },
                    model: self.zapper_thread_model(zapper, cx),
                    base: if base.is_empty() {
                        "HEAD".into()
                    } else {
                        base.to_owned()
                    },
                }
            }
        };
        let id = form.id.clone();
        self.send_zapper_command(id, revision, action, after, cx);
    }

    pub(super) fn send_zapper_command(
        &mut self,
        id: String,
        expected_revision: Option<u32>,
        action: ZapperAction,
        after: ZapperAfter,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = self
            .state
            .read(cx)
            .experiment_scope()
            .filter(|scope| settings::zappers_enabled(scope, cx))
        else {
            return;
        };
        let from_issue_panel = std::mem::take(&mut self.zapper_ui.issue_command);
        if self.zapper_ui.pending {
            return;
        }
        if matches!(after, ZapperAfter::Created)
            && !self.zapper_ui.page.as_ref().is_some_and(|f| f.cloud)
        {
            let key = &self.zapper_ui.computer;
            if !self.zapper_computer_choices(cx).iter().any(|c| {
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
        let cloud_create = if matches!(after, ZapperAfter::Created)
            && self.zapper_ui.page.as_ref().is_some_and(|f| f.cloud)
        {
            let projects = self.state.read(cx).cloud_sidebar_projects(cx);
            let project = self
                .zapper_ui
                .page
                .as_ref()
                .and_then(|f| f.cloud_project.clone())
                .or_else(|| (projects.len() == 1).then(|| projects[0].clone()));
            let Some(project) = project else {
                self.show_notice(crate::toast::ToastKind::Error, "Choose a Cloud project", cx);
                return;
            };
            let pickers = self.chat(cx).composer().read(cx).pickers().clone();
            match pickers.update(cx, |pickers, cx| pickers.cloud_zapper_request(&project, cx)) {
                Ok(mut request) => {
                    let state = self.state.read(cx);
                    request["expectedAccountId"] = serde_json::json!(state.cloud_user_id());
                    request["expectedOrganizationId"] =
                        serde_json::json!(state.cloud_organization_id());
                    Some(request)
                }
                Err(error) => {
                    self.show_notice(crate::toast::ToastKind::Error, error, cx);
                    return;
                }
            }
        } else {
            None
        };
        let cloud_workspace = self
            .state
            .read(cx)
            .cloud_zapper_workspaces
            .get(&id)
            .cloned();
        let engine = if cloud_create.is_some() || cloud_workspace.is_some() {
            crate::computers::local_engine(cx)
        } else {
            self.zapper_state(cx).read(cx).engine().cloned()
        };
        let Some(engine) = engine else {
            return;
        };
        let home = self
            .state
            .read(cx)
            .zappers
            .iter()
            .find(|z| z.id == id)
            .map(|z| z.config.home_device_id.clone())
            .or_else(|| {
                self.zapper_ui
                    .page
                    .as_ref()
                    .filter(|page| page.id == id)
                    .map(|page| page.home.clone())
            });
        let mut action = action;
        if let (Some(create), ZapperAction::Create { config }) = (&cloud_create, &mut action) {
            config.coordinator_model.harness =
                create["agent"].as_str().unwrap_or("claude-code").to_owned();
            config.coordinator_model.model = create["model"].as_str().map(str::to_owned);
            config.coordinator_model.model_options = create["modelOptions"].as_object().cloned();
        }
        let mut command = ZapperCommand {
            command_id: uuid::Uuid::new_v4().to_string(),
            zapper_id: id,
            expected_revision,
            action,
        };
        if let ZapperAction::Delegate { worker, .. } = &mut command.action {
            worker.chat_id = format!(
                "{}{}",
                zuse_protocol::zappers::WORKER_CHAT_PREFIX,
                command.command_id
            );
        }
        if let Some(previous) = &self.zapper_ui.retry {
            let mut comparable = command.clone();
            comparable.command_id = previous.command_id.clone();
            comparable.expected_revision = previous.expected_revision;
            if let ZapperAction::Delegate { worker, .. } = &mut comparable.action {
                worker.chat_id = format!(
                    "{}{}",
                    zuse_protocol::zappers::WORKER_CHAT_PREFIX,
                    previous.command_id
                );
            }
            if serde_json::to_value(&comparable).ok() == serde_json::to_value(previous).ok() {
                command = previous.clone();
            }
        }
        self.zapper_ui.retry = Some(command.clone());
        let command_id = command.command_id.clone();
        let mut params = serde_json::to_value(command).unwrap();
        if matches!(after, ZapperAfter::Created) {
            params["introduce"] = true.into();
        }
        if let Some(create) = cloud_create {
            params["cloudCreate"] = create;
        } else if let Some(workspace) = cloud_workspace {
            params["cloudWorkspaceId"] = workspace.into();
        } else if let Some(home) = home {
            params["targetDeviceId"] = serde_json::json!(home);
        }
        if params.get("cloudCreate").is_some() || params.get("cloudWorkspaceId").is_some() {
            let state = self.state.read(cx);
            params["expectedAccountId"] = serde_json::json!(state.cloud_user_id());
            params["expectedOrganizationId"] = serde_json::json!(state.cloud_organization_id());
        }
        let organization = self
            .state
            .read(cx)
            .cloud_organization_id()
            .map(str::to_owned);
        self.zapper_ui.pending = true;
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(zuse_protocol::control::ZAPPER_COMMAND, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.zapper_ui.retry.as_ref().is_none_or(|command| command.command_id != command_id)
                    || this.state.read(cx).experiment_scope().as_ref() != Some(&scope)
                    || !settings::zappers_enabled(&scope, cx)
                {
                    return;
                }
                this.zapper_ui.pending = false;
                if this.state.read(cx).cloud_organization_id() != organization.as_deref() {
                    this.zapper_ui.retry = None;
                    cx.notify();
                    return;
                }
                match result {
                    Ok(value) => {
                        this.zapper_ui.retry = None;
                        if let Some(panel) =
                            this.zapper_ui.issues.as_ref().filter(|_| from_issue_panel)
                        {
                            panel.update(cx, |p, cx| p.committed(cx));
                        }
                        this.zapper_ui.loaded = None;
                        if let Some(workspace) = value["cloudWorkspaceId"].as_str() {
                            if let Ok(zapper) = serde_json::from_value::<Zapper>(value.clone()) {
                                this.state.update(cx, |state, cx| {
                                    if value["cloudComputer"].is_object() {
                                        state.note_created_cloud_workspace(&value["cloudComputer"], &serde_json::json!({}), cx);
                                    }
                                    state.cloud_zapper_workspaces.insert(zapper.id.clone(), workspace.to_owned());
                                    state.zappers.retain(|z| z.id != zapper.id);
                                    state.zappers.push(zapper);
                                    cx.notify();
                                });
                            }
                        }
                        let coordinator = serde_json::from_value::<Option<Zapper>>(value)
                            .ok()
                            .flatten()
                            .map(|zapper| zapper.coordinator_chat_id);
                        this.finish_zapper_command(after, coordinator, cx);
                    }
                    Err(error) => {
                        // The engine answered: nothing was written, so the
                        // next attempt is a new command at the current revision.
                        if !zuse_protocol::zappers::command_outcome_unknown(&error.to_string()) {
                            this.zapper_ui.retry = None;
                        }
                        if let Some(panel) =
                            this.zapper_ui.issues.as_ref().filter(|_| from_issue_panel)
                        {
                            panel.update(cx, |p, cx| p.failed(error.to_string(), cx));
                        }
                        let error = error.to_string();
                        if let Some(current) = this.rebase_file_draft(&error) {
                            this.zapper_ui.loaded = None;
                            this.show_notice(
                                crate::toast::ToastKind::Error,
                                format!("This file changed while you were editing. Your draft is kept; saving again replaces version {current}."),
                                cx,
                            )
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
        }) = self.zapper_ui.dialog.as_mut()
        else {
            return None;
        };
        if !error.contains(&format!("conflict on {}:", file.path)) {
            return None;
        }
        file.version = current;
        Some(current)
    }

    fn finish_zapper_command(
        &mut self,
        after: ZapperAfter,
        coordinator: Option<String>,
        cx: &mut Context<Self>,
    ) {
        match after {
            ZapperAfter::Stay => {}
            ZapperAfter::CloseDialog => self.zapper_ui.dialog = None,
            ZapperAfter::LeavePage => self.leave_zapper_page(cx),
            ZapperAfter::Created => {
                self.zapper_ui.page = None;
                if let Some(chat) = coordinator.filter(|_| matches!(self.route, Route::Zapper)) {
                    if self.open_cloud_zapper_chat(&chat, cx) {
                        return;
                    }
                    let computer = &self.zapper_ui.computer;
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
            ZapperAfter::OpenCoordinator => {
                if let Some(chat) = coordinator {
                    self.open_chat(chat, cx);
                }
            }
        }
    }

    fn zapper_avatar_picker(
        &self,
        current: &ZapperAvatar,
        image: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Picking a robot or colour means "use the robot", so it also clears
        // a picture; the robot stays the fallback either way.
        let set = |avatar: ZapperAvatar| {
            cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, _, cx| {
                if let Some(form) = this.zapper_ui.page.as_mut() {
                    form.avatar = avatar.clone();
                    form.image = None;
                }
                cx.notify();
            })
        };
        let mut mascots = div().flex().flex_wrap().gap(px(6.0));
        for mascot in zapper_mascots::MASCOTS {
            let avatar = ZapperAvatar {
                mascot: mascot.id.into(),
                color: current.color.clone(),
            };
            let active = !image && mascot.id == current.mascot;
            let label = format!("{}: {}", mascot.name, mascot.about);
            mascots = mascots.child(
                div()
                    .id(SharedString::from(format!("zapper-mascot-{}", mascot.id)))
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
                    .child(zapper_mascot(&ZapperFace::mascot(avatar.clone()), 32.0))
                    .on_click(set(avatar.clone())),
            );
        }
        let mut colors = div().flex().items_center().gap(px(6.0));
        for color in zapper_mascots::COLORS {
            let active = !image && color.id == current.color;
            colors = colors.child(
                div()
                    .id(SharedString::from(format!("zapper-color-{}", color.id)))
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
                    .on_click(set(ZapperAvatar {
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
                    .id("zapper-upload-image")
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
                    .on_click(cx.listener(|this, _, _, cx| this.upload_zapper_picture(cx))),
            )
            .when(image, |d| {
                d.child(
                    widgets::ghost_action(theme)
                        .id("zapper-remove-image")
                        .role(gpui::Role::Button)
                        .child(
                            icon(icons::CLOSE)
                                .size(px(13.0))
                                .text_color(theme.text_muted),
                        )
                        .child("Use robot")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(form) = this.zapper_ui.page.as_mut() {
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
                            .id("zapper-shuffle")
                            .role(gpui::Role::Button)
                            .child(
                                icon(icons::REFRESH)
                                    .size(px(13.0))
                                    .text_color(theme.text_muted),
                            )
                            .child("Shuffle")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(form) = this.zapper_ui.page.as_mut() {
                                    form.avatar = zapper_mascots::default_avatar(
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

    fn zapper_repo_choices(&self, cx: &App) -> Vec<RepoChoice> {
        let state = self.zapper_state(cx).read(cx);
        repo_choices(&state.spaces, &state.devices)
    }

    /// The choices the repository search currently shows, in list order.
    fn zapper_visible_repos(&self, cx: &App) -> Vec<RepoChoice> {
        let Some(form) = self.zapper_ui.page.as_ref() else {
            return vec![];
        };
        let query = form
            .repo_search
            .as_ref()
            .map(|input| input.read(cx).text().to_owned())
            .unwrap_or_default();
        let choices = self.zapper_repo_choices(cx);
        filter_repo_choices(&query, &choices)
            .into_iter()
            .map(|index| choices[index].clone())
            .collect()
    }

    fn toggle_zapper_repository(&mut self, choice: &RepoChoice, cx: &mut Context<Self>) {
        if let Some(form) = self.zapper_ui.page.as_mut() {
            toggle_repository(&mut form.repositories, choice);
        }
        cx.notify();
    }

    /// Arrows move the highlight, Enter switches the highlighted repository
    /// and Escape clears the search. Other keys go on to the form.
    fn zapper_repo_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let key = popover::classify_key(
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        );
        let visible = self.zapper_visible_repos(cx);
        let Some(form) = self.zapper_ui.page.as_mut() else {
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
                self.toggle_zapper_repository(&choice, cx);
            }
            popover::MenuKey::Escape => {
                let Some(input) = form.repo_search.clone() else {
                    return;
                };
                if input.read(cx).text().is_empty() && form.repo_active.is_none() {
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

    fn zapper_repository_picker(
        &self,
        selected: &[ZapperRepository],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choices = self.zapper_repo_choices(cx);
        if choices.is_empty() {
            return widgets::section_card(theme)
                .mt(px(0.0))
                .p(px(16.0))
                .text_size(crate::typography::text_sm())
                .text_color(theme.text_muted)
                .child("No projects yet. Add one from GitHub or a folder on this device.")
                .into_any_element();
        }
        let Some(form) = self.zapper_ui.page.as_ref() else {
            return div().into_any_element();
        };
        let Some(search) = form.repo_search.clone() else {
            return div().into_any_element();
        };
        let active = form.repo_active;
        let scroll = form.repo_scroll.clone();
        let query = search.read(cx).text().to_owned();
        let visible = self.zapper_visible_repos(cx);

        let search_row = catalog_ui::search_field(theme, None, search.into_any_element())
            .h(px(32.0))
            .when(!query.is_empty(), |field| {
                field.child(
                    div()
                        .id("zapper-repo-search-clear")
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
                            if let Some(form) = this.zapper_ui.page.as_mut() {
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
                                .id(SharedString::from(format!("zapper-repo-chip-{space_id}")))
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
                                    if let Some(form) = this.zapper_ui.page.as_mut() {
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
            let spaces = self.zapper_state(cx).read(cx).spaces.clone();
            let mut rows = div()
                .id("zapper-repo-list")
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
                            "zapper-repo-{}",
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
                                .children(detail),
                        )
                        .child(widgets::select_check(theme, checked))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(form) = this.zapper_ui.page.as_mut() {
                                form.repo_active = Some(index);
                            }
                            this.toggle_zapper_repository(&choice, cx);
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
            .id("zapper-repo-picker")
            .flex()
            .flex_col()
            .gap(px(LABEL_GAP))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                this.zapper_repo_key(event, cx)
            }))
            .child(search_row)
            .children(chips)
            .child(list)
            .into_any_element()
    }

    /// A − value + control for a bounded count.
    fn zapper_stepper(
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
                    if let Some(form) = this.zapper_ui.page.as_mut() {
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

    /// Each paired computer owns its project catalog and its Zapper commands.
    /// Keep the identity draft when switching, never carry project access across hosts.
    fn zapper_machine_picker(
        &self,
        home: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut row = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .child(
                icon(icons::MONITOR)
                    .size(px(14.))
                    .text_color(theme.text_muted),
            )
            .child(widgets::field_label(theme, "Run on"));
        let cloud = self.zapper_ui.page.as_ref().is_some_and(|f| f.cloud);
        row = row.child(
            chip(
                "new-zapper-cloud".to_owned(),
                "Cloud".to_owned(),
                cloud,
                theme,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.zapper_ui.pending {
                    if let Some(form) = this.zapper_ui.page.as_mut() {
                        form.cloud = true;
                    }
                    let pickers = this.chat(cx).composer().read(cx).pickers().clone();
                    pickers.update(cx, |pickers, cx| pickers.prepare_cloud_zapper(cx));
                    cx.notify();
                }
            })),
        );
        let choices = self.zapper_computer_choices(cx);
        if !cloud
            && (choices.is_empty()
                || (choices.len() == 1 && self.zapper_state(cx).read(cx).devices.len() > 1))
        {
            return row.child(self.zapper_device_chips(home, true, false, theme, cx));
        }
        for choice in choices {
            let active = !cloud && choice.device_id == home;
            let key = choice.key;
            let device = choice.device_id;
            let label = if choice.online {
                choice.label
            } else {
                format!("{} (offline)", choice.label)
            };
            let enabled = choice.online && !self.zapper_ui.pending;
            row = row.child(
                chip(format!("new-zapper-computer-{key}"), label, active, theme)
                    .when(!enabled, |d| d.opacity(0.5))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !enabled || active || this.zapper_ui.pending {
                            return;
                        }
                        this.zapper_ui.computer = key.clone();
                        if let Some(form) = this.zapper_ui.page.as_mut() {
                            form.cloud = false;
                            form.home = device.clone();
                            form.worker_device = device.clone();
                            form.repositories.clear();
                            form.known_spaces = None;
                            form.repo_active = None;
                            form.repo_scroll = gpui::ScrollHandle::new();
                            if let Some(input) = &form.repo_search {
                                input.update(cx, |input, cx| input.set_text("", cx));
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        if cloud {
            for project in self.state.read(cx).cloud_sidebar_projects(cx) {
                let id = project["projectId"].as_str().unwrap_or_default().to_owned();
                let label = project["repositoryIdentity"]
                    .as_str()
                    .unwrap_or(&id)
                    .to_owned();
                let selected = self
                    .zapper_ui
                    .page
                    .as_ref()
                    .and_then(|f| f.cloud_project.as_ref())
                    .is_some_and(|p| p["projectId"] == project["projectId"]);
                row = row.child(
                    chip(format!("zapper-cloud-project-{id}"), label, selected, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(form) = this.zapper_ui.page.as_mut() {
                                form.cloud_project = Some(project.clone());
                            }
                            cx.notify();
                        }),
                    ),
                );
            }
        }
        row
    }

    fn zapper_device_chips(
        &self,
        selected: &str,
        home: bool,
        locked: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let devices = self.zapper_state(cx).read(cx).devices.clone();
        let mut chips = div().flex().flex_wrap().justify_end().gap(px(4.0));
        for device in devices {
            let active = selected == device.id;
            let id = device.id.clone();
            chips = chips.child(
                chip(
                    format!("zapper-device-{home}-{id}"),
                    device.name,
                    active,
                    theme,
                )
                .when(locked && !active, |d| d.opacity(0.4))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = this.zapper_ui.page.as_mut() {
                        if !home {
                            form.worker_device = id.clone();
                        } else if form.zapper.is_none() {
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
    fn zapper_model_label(&self, zapper: Option<&Zapper>, cx: &App) -> String {
        let model = match zapper {
            Some(zapper) => self.zapper_thread_model(zapper, cx),
            None => self.zapper_default_model(cx),
        };
        let harness = zuse_protocol::HarnessId::try_from(model.harness.clone())
            .map(|h| {
                let options = model.model_options.clone().unwrap_or_default();
                crate::pickers::harness_display_name(crate::pickers::entry(h, &options)).to_owned()
            })
            .unwrap_or(model.harness);
        match model.model {
            Some(id) => {
                let label = crate::pickers::known_model_label(&id).unwrap_or(id);
                format!("{harness} · {label}")
            }
            None => harness,
        }
    }

    /// The fields shared by the New Zapper page and the panel editor: name,
    /// what it should do, repositories, then Advanced (collapsed).
    fn zapper_form_fields(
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
        let spaces = self.zapper_state(cx).read(cx).spaces.clone();
        let form = self.zapper_ui.page.as_mut().unwrap();
        if std::mem::take(&mut form.focus_pending) {
            window.focus(&form.inputs[0].focus_handle(cx), cx);
        }
        if let Some(known) = &form.known_spaces {
            let added: Vec<_> = spaces.iter().filter(|s| !known.contains(&s.id)).collect();
            if !added.is_empty() {
                form.repositories
                    .extend(added.into_iter().map(|space| ZapperRepository {
                        space_id: space.id.clone(),
                        device_id: space.device_id.clone(),
                    }));
                form.known_spaces = None;
            }
        }
        let avatar = form.avatar.clone();
        let face = ZapperFace {
            avatar: avatar.clone(),
            image: form.image.clone().map(SharedString::from),
            mood: Default::default(),
        };
        let name = form.inputs[0].clone();
        let purpose = form.inputs[1].clone();
        let editing = form.zapper.is_some();
        let selected = form.repositories.clone();
        let character_open = compact || form.character_open;
        let cloud = form.cloud;
        let projects_open = !cloud && (compact || form.projects_open);
        let (home, worker_device) = (form.home.clone(), form.worker_device.clone());
        let (advanced_open, max_workers, max_followups) =
            (form.advanced_open, form.max_workers, form.max_followups);
        let weekly_review = form.weekly_review;
        let collaborators = form.collaborators.clone();
        let zapper = form.zapper.clone();
        let multiple_devices = self.zapper_state(cx).read(cx).devices.len() > 1;
        let identity = div().flex().items_center().gap(px(12.0));
        let identity = if compact {
            identity.child(zapper_mascot(&face, 48.0)).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(labelled(&theme, "Name", name, 36.0, cx)),
            )
        } else {
            identity
                .child(
                    div()
                        .id("zapper-character")
                        .role(gpui::Role::Button)
                        .aria_label("Change character")
                        .aria_expanded(character_open)
                        .tip("Change character")
                        .flex_none()
                        .size(px(42.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.))
                        .bg(theme.element_active)
                        .cursor_pointer()
                        .hover(|d| d.bg(theme.element_hover))
                        .child(zapper_mascot(&face, 30.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(form) = this.zapper_ui.page.as_mut() {
                                form.character_open = !form.character_open;
                            }
                            cx.notify();
                        })),
                )
                .child(div().flex_1().min_w_0().child(text_box(name, 40., cx)))
        };
        let character = character_open.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .when(compact, |d| {
                    d.child(widgets::field_label(&theme, "Character"))
                })
                .child(self.zapper_avatar_picker(&avatar, face.image.is_some(), &theme, cx))
        });
        let purpose = div()
            .flex()
            .flex_col()
            .gap(px(LABEL_GAP))
            .child(field_heading(
                &theme,
                "What should it do?",
                None,
                Some(hint(&theme, "Optional").into_any_element()),
            ))
            .child(text_box(purpose, if compact { 96.0 } else { 74.0 }, cx));
        let add = widgets::action_button(&theme, ActionTone::Outlined)
            .id("zapper-add-project")
            .role(gpui::Role::Button)
            .child(icon(icons::PLUS).size(px(12.0)).text_color(theme.text))
            .child(if compact { "Add" } else { "Add project" })
            .on_click(cx.listener(|this, _, _, cx| {
                let known = this
                    .zapper_state(cx)
                    .read(cx)
                    .spaces
                    .iter()
                    .map(|s| s.id.clone())
                    .collect();
                if let Some(form) = this.zapper_ui.page.as_mut() {
                    form.known_spaces = Some(known);
                }
                let home = this.zapper_ui.page.as_ref().map(|form| form.home.clone());
                this.open_project_setup(home, cx);
            }));
        let repositories = projects_open.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(LABEL_GAP))
                .child(field_heading(
                    &theme,
                    if compact { "Repositories" } else { "Projects" },
                    compact.then_some("Threads this Zapper starts work in the ones you pick."),
                    Some(add.into_any_element()),
                ))
                .child(self.zapper_repository_picker(&selected, &theme, cx))
        });

        let row = |title: &'static str, detail: &'static str, control: AnyElement, first| {
            widgets::card_row(&theme, first)
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(widgets::row_title(&theme, title))
                        .child(hint(&theme, detail)),
                )
                .child(control)
        };
        let model = self.zapper_model_label(zapper.as_ref(), cx);
        let summary = format!("{model} · {max_workers} at once · {max_followups} follow-ups");
        let toggle = div()
            .id("zapper-advanced")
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
            .when(compact && !advanced_open, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(hint(&theme, summary)),
                )
            })
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = this.zapper_ui.page.as_mut() {
                    form.advanced_open = !form.advanced_open;
                    if form.advanced_open {
                        form.projects_open = false;
                    }
                }
                cx.notify();
            }));
        let advanced = advanced_open.then(|| {
            let mut card = widgets::section_card(&theme).mt(px(0.0)).child(row(
                "Model",
                "Change it later from the Zapper's chat",
                div()
                    .flex_none()
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text_muted)
                    .child(model)
                    .into_any_element(),
                true,
            ));
            if multiple_devices && !cloud {
                if editing {
                    let host = self.zapper_device_chips(&home, true, true, &theme, cx);
                    card = card.child(row("Runs on", "Where the Zapper itself lives", host, false));
                }
                let workers = self.zapper_device_chips(&worker_device, false, false, &theme, cx);
                card = card.child(row(
                    "Threads run on",
                    "Default device for new threads",
                    workers,
                    false,
                ));
            }
            let workers = self.zapper_stepper(
                "zapper-max-workers",
                max_workers,
                MAX_WORKERS,
                |form, value| form.max_workers = value,
                &theme,
                cx,
            );
            let followups = self.zapper_stepper(
                "zapper-max-followups",
                max_followups,
                MAX_FOLLOWUPS,
                |form, value| form.max_followups = value,
                &theme,
                cx,
            );
            let review = chip(
                "zapper-memory-review",
                if weekly_review { "On" } else { "Off" }.into(),
                weekly_review,
                &theme,
            )
            .role(gpui::Role::Button)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = this.zapper_ui.page.as_mut() {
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
            if let Some(current) = &zapper {
                let mut peers = div().flex().flex_wrap().gap(px(6.));
                let mut count = 0;
                for other in self.zapper_state(cx).read(cx).zappers.iter().filter(|p| {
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
                                if let Some(form) = this.zapper_ui.page.as_mut() {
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
                                .child(hint(&theme,"Enable on both Zappers to exchange questions and read Markdown in each other’s shared/ folder."))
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
        let fields = div()
            .flex()
            .flex_col()
            .gap(px(if compact { 20.0 } else { 16.0 }))
            .child(identity)
            .children(character)
            .child(purpose);
        if compact {
            return fields.children(repositories).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(LABEL_GAP))
                    .child(toggle)
                    .children(advanced),
            );
        }

        // Always show the project a new Zapper inherits, even with the picker closed.
        let project = match selected.as_slice() {
            [] => "Choose projects".to_owned(),
            [repo] => self
                .zapper_repo_choices(cx)
                .into_iter()
                .find(|c| c.space_id == repo.space_id && c.device_id == repo.device_id)
                .map(|c| match c.device {
                    Some(device) => format!("{} · {device}", c.name),
                    None => c.name,
                })
                .unwrap_or_else(|| "Removed project".to_owned()),
            many => format!("{} projects", many.len()),
        };
        let project_toggle = div()
            .id("zapper-projects")
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(format!("Projects: {project}")))
            .aria_expanded(projects_open)
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .text_color(theme.text_muted)
            .text_size(crate::typography::text_sm())
            .hover(|d| d.text_color(theme.text_strong))
            .child(
                icon(icons::FOLDER)
                    .size(px(14.))
                    .text_color(theme.text_muted)
                    .flex_none(),
            )
            .child(div().min_w_0().truncate().child(project))
            .child(
                icon(if projects_open {
                    icons::ALT_ARROW_UP
                } else {
                    icons::ALT_ARROW_DOWN
                })
                .size(px(11.))
                .text_color(theme.text_muted)
                .flex_none(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = this.zapper_ui.page.as_mut() {
                    form.projects_open = !form.projects_open;
                    if form.projects_open {
                        form.advanced_open = false;
                    }
                }
                cx.notify();
            }));
        fields
            .child(self.zapper_machine_picker(&home, &theme, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .when(!cloud, |d| d.child(project_toggle))
                    .child(toggle.flex_none()),
            )
            .children(repositories)
            .children(advanced)
    }

    pub(super) fn render_new_zapper_dialog(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.zapper_ui.page.is_none() {
            self.zapper_ui.page = Some(self.build_zapper_form(None, Kind::Config, false, cx));
        }
        let theme = Theme::of(cx).for_popup();
        let saving = self.zapper_ui.pending;
        let page_scroll = self.zapper_ui.page.as_ref().map(|f| f.page_scroll.clone());
        let fields = self.zapper_form_fields(false, window, cx);
        let submit = if saving {
            "Creating…"
        } else {
            "Create Zapper"
        };
        let actions = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(
                widgets::text_action(&theme, ActionTone::Quiet, "Cancel")
                    .id("zapper-cancel")
                    .role(gpui::Role::Button)
                    .on_click(cx.listener(|this, _, _, cx| this.leave_zapper_page(cx))),
            )
            .child(
                popover::btn_primary(&theme, submit)
                    .id("zapper-save")
                    .role(gpui::Role::Button)
                    .when(saving, |d| d.opacity(0.6))
                    .on_click(cx.listener(|this, _, _, cx| this.submit_zapper_form(false, cx))),
            );
        let card = popover::dialog_card(&theme)
            .id("zapper-page")
            .debug_selector(|| "zapper-page".into())
            .role(gpui::Role::Dialog)
            .aria_label("New Zapper")
            .w(px(460.).min(viewport.width - px(32.)))
            .gap(px(18.))
            .child(popover::dialog_title(&theme, "New Zapper"))
            .child(
                div()
                    .id("zapper-page-body")
                    .max_h((viewport.height - px(168.)).max(px(100.)))
                    .overflow_y_scroll()
                    .when_some(page_scroll, |d, scroll| d.track_scroll(&scroll))
                    .child(fields),
            )
            .child(actions)
            .into_any_element();
        popover::modal("new-zapper-dialog", viewport, card)
    }

    /// Editing lives in the right panel, beside the conversation it configures.
    pub(super) fn render_zapper_editor(
        &mut self,
        zapper: &Zapper,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let saving = self.zapper_ui.pending;
        let fields = self.zapper_form_fields(true, window, cx);
        let manage = self.zapper_manage(zapper, &theme, cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("zapper-editor-body")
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
                            .id("zapper-editor-cancel")
                            .role(gpui::Role::Button)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zapper_ui.page = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        popover::btn_primary(
                            &theme,
                            if saving { "Saving…" } else { "Save changes" },
                        )
                        .id("zapper-editor-save")
                        .role(gpui::Role::Button)
                        .when(saving, |d| d.opacity(0.6))
                        .on_click(cx.listener(|this, _, _, cx| this.submit_zapper_form(false, cx))),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_zapper_dialog(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let saving = self.zapper_ui.pending;
        let form = self.zapper_ui.dialog.as_mut()?;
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
                    zuse_protocol::presentation::zapper_files::reserved_about(&file.path)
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
                                .child(name[path.len() + 1..].to_owned()),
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
                .client_of(&self.zapper_ui.computer)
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
                    chip(format!("zapper-thread-space-{id}"), name, active, &theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(form) = this.zapper_ui.dialog.as_mut() {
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
            .id("zapper-dialog-card")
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
                            .id("zapper-dialog-cancel")
                            .role(gpui::Role::Button)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zapper_ui.dialog = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        if destructive {
                            popover::btn_danger(&theme, submit)
                        } else {
                            popover::btn_primary(&theme, submit)
                        }
                        .id("zapper-dialog-save")
                        .role(gpui::Role::Button)
                        .when(saving, |d| d.opacity(0.6))
                        .on_click(cx.listener(|this, _, _, cx| this.submit_zapper_form(true, cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("zapper-dialog", viewport, card))
    }
}

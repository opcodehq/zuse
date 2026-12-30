//! An Intern's Drive: who it is and what it keeps, the files saved last, and
//! folders to open. The browser's is `features/interns/Drive.tsx`.
use super::super::intern_forms::file_action;
use super::*;
use zuse_protocol::presentation::intern_files::{
    FolderEntry, age_group, document_body, document_preview, document_title, file_name,
    folder_page, latest, nearest_folder, parent, recent_files, reserved_about, reserved_role,
    search_files,
};
use zuse_viewport::input::TextInput;
use zuse_viewport::intern_issues::short_time;

/// The documents that say what the Intern does and knows, then the ones it
/// needs less often. Its identity comes before both.
const IDENTITY: &str = "SOUL.md";
const MAIN: [&str; 4] = ["INSTRUCTIONS.md", "MEMORY.md", "NOTES.md", "AGENTS.md"];
const MORE: [&str; 3] = ["USER.md", "DIGEST.md", "WORKERS.md"];
const RECENT: usize = 4;
/// Files listed at a time.
const PAGE: usize = 50;

/// Where each Intern's Drive is, kept while the panel shows other pages.
#[derive(Default)]
pub(super) struct Drive {
    /// The open folder by Intern. None is the front of Drive.
    places: std::collections::HashMap<String, String>,
    search: Option<Entity<TextInput>>,
    /// Pages of files shown beyond the first.
    more: usize,
    /// The `…` menu of the open folder or file.
    menu: popover::Popup<()>,
}

impl Drive {
    /// Closes the search and the menu and lists from the top: the page they
    /// were opened on is no longer on show.
    pub(super) fn leave(&mut self) {
        self.search = None;
        self.more = 0;
        self.menu = Default::default();
    }
}

/// Where Drive goes once a command is done: the folder it put something in,
/// and a file's old and new path.
pub(in crate::shell) struct DriveStep {
    folder: String,
    moved: Option<(String, String)>,
}

impl DriveStep {
    pub(in crate::shell) fn after(action: &InternAction) -> Option<Self> {
        let (folder, moved) = match action {
            InternAction::WriteFile {
                path,
                expected_version: 0,
                ..
            } => (parent(path), None),
            InternAction::CreateFolder { path } => (path.as_str(), None),
            InternAction::MoveFolder { to, .. } => (to.as_str(), None),
            InternAction::MoveFile { path, to, .. } => {
                (parent(to), Some((path.clone(), to.clone())))
            }
            _ => return None,
        };
        Some(Self {
            folder: folder.to_owned(),
            moved,
        })
    }
}

/// The newest version of `path`; history listings carry several.
fn latest_file<'a>(files: &'a [InternFile], path: &str) -> Option<&'a InternFile> {
    files
        .iter()
        .filter(|f| f.path == path)
        .max_by_key(|f| f.version)
}

fn grid(columns: u16) -> gpui::Div {
    div().grid().grid_cols(columns).gap(px(parts::GAP))
}

fn tile_label(text: &'static str) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(12.0))
        .line_height(crate::typography::ui_rems(16.0))
        .text_color(parts::quiet())
        .child(text)
}

impl Shell {
    pub(in crate::shell) fn follow_in_drive(
        &mut self,
        intern: &str,
        step: DriveStep,
        cx: &mut Context<Self>,
    ) {
        self.open_drive_folder(intern.to_owned(), step.folder, cx);
        let Some((from, to)) = step.moved else {
            return;
        };
        let page = InternPage::File(from);
        let tabs = &self.intern_ui.tabs;
        if self.intern_ui.tabs_intern.as_deref() != Some(intern)
            || !tabs.open_tabs().contains(&page)
        {
            return;
        }
        let active = tabs.is_active(&page);
        self.close_intern_page(&page, cx);
        if active {
            self.show_intern_page(InternPage::File(to), cx);
        }
    }

    pub(super) fn open_drive_folder(
        &mut self,
        intern: String,
        folder: String,
        cx: &mut Context<Self>,
    ) {
        // A command can finish after another Intern was opened.
        let on_show = self.intern_ui.tabs_intern.as_deref() == Some(intern.as_str());
        let drive = &mut self.intern_ui.drive;
        drive.places.insert(intern, folder);
        if on_show {
            drive.leave();
        }
        cx.notify();
    }

    /// What a file is called in the panel: its role, else its own title.
    pub(super) fn intern_file_label(&self, path: &str) -> String {
        match (
            reserved_role(path),
            latest_file(&self.intern_ui.files, path),
        ) {
            (Some(role), _) => role.to_owned(),
            (None, Some(file)) => document_title(file),
            (None, None) => file_name(path).to_owned(),
        }
    }

    pub(super) fn intern_drive(
        &mut self,
        intern: &Intern,
        files: &[InternFile],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(search) = self.intern_ui.drive.search.clone() {
            return self.drive_search(&search, files, theme, cx);
        }
        let at = self
            .intern_ui
            .drive
            .places
            .get(&intern.id)
            .map(|at| nearest_folder(files, &intern.folders, at))
            .unwrap_or_default();
        if at.is_empty() {
            self.drive_front(intern, files, theme, cx)
        } else {
            self.drive_folder(intern, &at, files, theme, cx)
        }
    }

    /// The front of Drive: the Intern's own documents by what they say, the
    /// files saved last, then every folder.
    fn drive_front(
        &mut self,
        intern: &Intern,
        files: &[InternFile],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let loaded = self.intern_ui.files_intern.as_deref() == Some(intern.id.as_str());
        let page = folder_page(files, &intern.folders, "");
        let mut recent = recent_files(files);
        recent.truncate(RECENT);
        let loose: Vec<_> = page
            .files
            .iter()
            .copied()
            .filter(|f| !recent.iter().any(|r| r.path == f.path))
            .collect();
        let title = if recent.iter().any(|f| f.updated_at.is_some()) {
            "Recent files"
        } else {
            "Files"
        };
        let mut view = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(self.drive_identity(intern, files, cx))
            .child(grid(2).children(MAIN.map(|path| self.drive_document(path, true, files, cx))))
            .child(grid(3).children(MORE.map(|path| self.drive_document(path, false, files, cx))))
            .child(
                parts::heading(title)
                    .mt(px(12.0))
                    .child(self.drive_tools(intern, "", cx)),
            );
        if !loaded && files.is_empty() {
            return view.child(parts::hint("Loading files…")).into_any_element();
        }
        if recent.is_empty() {
            view = view.child(parts::hint(format!(
                "Files you or {} save show up here.",
                intern.config.name
            )));
        } else {
            view = view.child(self.drive_card(&recent, true, theme, cx));
        }
        if !page.folders.is_empty() {
            view = view.child(self.drive_folders(intern, page.folders, 3, cx));
        }
        if !loose.is_empty() {
            view = view.child(self.drive_files(&loose, false, false, theme, cx));
        }
        view.into_any_element()
    }

    /// How the Intern thinks and speaks, in its own colour beside its face.
    fn drive_identity(
        &self,
        intern: &Intern,
        files: &[InternFile],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use zuse_viewport::intern_avatar::{has_picture, round_picture};
        let (fill, ink) = parts::own_color(intern);
        let text = latest_file(files, IDENTITY)
            .and_then(|file| document_preview(&file.content))
            .unwrap_or_else(|| format!("How {} thinks and speaks", intern.config.name));
        let face = super::super::intern_avatar::intern_face_in(
            self.intern_state(cx).read(cx),
            self.state.read(cx),
            intern,
            cx,
        )
        .on_own_color();
        let face = if has_picture(&face) {
            round_picture(&face, 68.0).right(px(22.0)).bottom(px(22.0))
        } else {
            intern_mascot(&face, 108.0).right(px(-2.0)).bottom(px(-8.0))
        };
        // In a row, so the tile takes the width and its text the height.
        div()
            .flex()
            .child(
                parts::color_tile("intern-about-SOUL.md", fill, ink)
                    .aria_label("Identity")
                    .pl(px(16.0))
                    .pr(px(116.0))
                    .pt(px(16.0))
                    .pb(px(18.0))
                    .child(tile_label("Identity").text_color(ink.opacity(0.78)))
                    .child(
                        div()
                            .mt(px(6.0))
                            .min_h(crate::typography::ui_rems(46.0))
                            .text_size(crate::typography::ui_rems(17.0))
                            .line_height(crate::typography::ui_rems(23.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .line_clamp(3)
                            .child(SensitiveText::new(text)),
                    )
                    .child(face.absolute())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_intern_page(InternPage::File(IDENTITY.into()), cx)
                    })),
            )
            .into_any_element()
    }

    /// One of the Intern's own documents: its role and how it begins.
    fn drive_document(
        &self,
        path: &'static str,
        tall: bool,
        files: &[InternFile],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let role = reserved_role(path).unwrap_or(path);
        let preview = latest_file(files, path).and_then(|file| document_preview(&file.content));
        let written = preview.is_some();
        let text = div()
            .text_size(crate::typography::ui_rems(12.5))
            .line_height(crate::typography::ui_rems(18.0))
            .text_color(if written {
                parts::strong()
            } else {
                parts::faint()
            })
            .child(SensitiveText::new(
                preview.unwrap_or_else(|| "Nothing yet".into()),
            ));
        parts::tile(format!("intern-about-{path}"))
            .aria_label(if written {
                role.to_owned()
            } else {
                format!("{role}, empty")
            })
            .rounded(px(14.0))
            .px(px(14.0))
            .map(|d| {
                if tall {
                    d.h(crate::typography::ui_rems(100.0)).pt(px(12.0))
                } else {
                    d.h(crate::typography::ui_rems(56.0)).pt(px(10.0))
                }
            })
            .child(tile_label(role))
            .child(if tall {
                text.mt(px(5.0)).line_clamp(3)
            } else {
                text.mt(px(2.0)).truncate()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.show_intern_page(InternPage::File(path.into()), cx)
            }))
            .into_any_element()
    }

    /// Search, New file and New folder; new ones start in `folder`.
    fn drive_tools(&self, intern: &Intern, folder: &str, cx: &mut Context<Self>) -> gpui::Div {
        let prefix = if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        };
        let (for_file, for_folder) = (intern.clone(), intern.clone());
        let path = prefix.clone();
        parts::tools()
            .child(tool(
                "intern-search-files",
                icons::MAGNIFER,
                "Search files",
                |this, _, window, cx| this.open_drive_search("", window, cx),
                cx,
            ))
            .child(tool(
                "intern-new-document",
                icons::DOCUMENT_ADD,
                "New file",
                move |this, _, _, cx| {
                    let new = InternFile {
                        path: path.clone(),
                        ..Default::default()
                    };
                    this.open_intern_dialog(for_file.clone(), Kind::File(new), cx)
                },
                cx,
            ))
            .child(tool(
                "intern-new-folder",
                icons::FOLDER_ADD,
                "New folder",
                move |this, _, _, cx| {
                    this.open_intern_dialog(for_folder.clone(), Kind::Folder(prefix.clone()), cx)
                },
                cx,
            ))
    }

    pub(super) fn open_drive_search(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let search = cx.new(|cx| TextInput::new("Search files", window, cx));
        cx.observe(&search, |this, _, cx| {
            this.intern_ui.drive.more = 0;
            cx.notify()
        })
        .detach();
        search.update(cx, |search, cx| {
            search.set_value(query.to_owned(), cx);
            search.focus(cx)
        });
        self.intern_ui.drive.search = Some(search);
        cx.notify();
    }

    fn drive_search(
        &mut self,
        search: &Entity<TextInput>,
        files: &[InternFile],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = search.read(cx).value(cx);
        let found = search_files(files, &query);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.intern_ui.drive.search = None;
            this.intern_ui.drive.more = 0;
            cx.notify();
        };
        let bar = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .pt(px(4.0))
            .pb(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(36.0))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(10.0))
                    .bg(parts::tile_fill())
                    .text_size(crate::typography::ui_rems(13.0))
                    .child(
                        icon(icons::MAGNIFER)
                            .size(px(14.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(div().flex_1().min_w_0().child(search.clone()))
                    .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            close(this, cx);
                        }
                    })),
            )
            .child(tool(
                "intern-search-close",
                icons::CLOSE,
                "Close search",
                move |this, _, _, cx| close(this, cx),
                cx,
            ));
        let view = div().flex().flex_col().child(bar);
        if found.is_empty() {
            return view
                .child(parts::hint(format!("No file matches “{query}”.")))
                .into_any_element();
        }
        view.child(self.drive_files(&found, true, false, theme, cx))
            .into_any_element()
    }

    /// One folder's own page: its folders on top, then its files newest first.
    fn drive_folder(
        &mut self,
        intern: &Intern,
        at: &str,
        files: &[InternFile],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let page = folder_page(files, &intern.folders, at);
        let inside = format!("{at}/");
        let count = latest(files)
            .iter()
            .filter(|f| f.path.starts_with(&inside))
            .count();
        let above = parent(at).to_owned();
        let up = {
            let (id, above) = (intern.id.clone(), above.clone());
            div()
                .id("intern-drive-up")
                .debug_selector(|| "intern-drive-up".into())
                .role(gpui::Role::Button)
                .aria_label("Back")
                .tab_index(0)
                .self_start()
                .h(px(28.0))
                .mt(px(4.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(theme.text_muted)
                .hover(|d| d.text_color(theme.text_strong))
                .child(
                    icon(icons::ARROW_LEFT)
                        .size(px(15.0))
                        .text_color(theme.text_muted),
                )
                .child(if above.is_empty() {
                    "Drive".to_owned()
                } else {
                    file_name(&above).to_owned()
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_drive_folder(id.clone(), above.clone(), cx)
                }))
        };
        let menu = self.drive_menu(at, None, theme, cx);
        let title = div()
            .flex()
            .items_end()
            .justify_between()
            .gap(px(8.0))
            .pt(px(4.0))
            .pb(px(6.0))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_end()
                    .gap(px(8.0))
                    .child(
                        parts::huge(SensitiveText::new(file_name(at).to_owned()), 32.0, 38.0)
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        parts::huge(count.to_string(), 24.0, 24.0)
                            .flex_none()
                            .pb(px(5.0))
                            .text_color(parts::faint()),
                    ),
            )
            .child(self.drive_tools(intern, at, cx).pb(px(4.0)).child(menu));
        let empty = page.folders.is_empty() && page.files.is_empty();
        let mut view = div().flex().flex_col().gap(px(8.0)).child(up).child(title);
        if !page.folders.is_empty() {
            view = view.child(self.drive_folders(intern, page.folders, 2, cx));
        }
        if !page.files.is_empty() {
            view = view.child(self.drive_files(&page.files, false, true, theme, cx));
        }
        if empty {
            view = view.child(parts::hint("Nothing in this folder yet."));
        }
        let id = intern.id.clone();
        view.id("intern-drive-folder")
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "left" {
                    cx.stop_propagation();
                    this.open_drive_folder(id.clone(), above.clone(), cx);
                }
            }))
            .into_any_element()
    }

    fn drive_folders(
        &self,
        intern: &Intern,
        folders: Vec<FolderEntry>,
        columns: u16,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        grid(columns).children(folders.into_iter().map(|folder| {
            let (id, path) = (intern.id.clone(), folder.path.clone());
            parts::tile(format!("intern-folder:{path}"))
                .aria_label(SharedString::from(format!(
                    "{}, {} {}",
                    folder.name(),
                    folder.files,
                    if folder.files == 1 { "file" } else { "files" }
                )))
                .rounded(px(14.0))
                .h(px(68.0))
                .px(px(14.0))
                .pt(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            icon(icons::FOLDER)
                                .size(px(17.0))
                                .flex_none()
                                .text_color(parts::quiet()),
                        )
                        .when(folder.files > 0, |d| {
                            d.child(
                                div()
                                    .text_size(crate::typography::ui_rems(13.0))
                                    .line_height(px(17.0))
                                    .text_color(parts::faint())
                                    .child(folder.files.to_string()),
                            )
                        }),
                )
                .child(
                    div()
                        .mt(px(9.0))
                        .truncate()
                        .text_size(crate::typography::ui_rems(13.0))
                        .line_height(px(18.0))
                        .text_color(parts::strong())
                        .child(SensitiveText::new(folder.name().to_owned())),
                )
                .on_key_down(Self::drive_keys(path.clone(), None, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_drive_folder(id.clone(), path.clone(), cx)
                }))
        }))
    }

    /// Asks before renaming, moving or deleting the file at `version`, or the
    /// folder without one, with everything it acts on as Drive shows it.
    fn act_in_drive(
        &mut self,
        path: &str,
        version: Option<u32>,
        delete: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(intern) = self.selected_intern(cx) else {
            return;
        };
        let kind = file_action(
            path,
            version,
            &self.intern_ui.files,
            &intern.folders,
            delete,
        );
        self.open_intern_dialog(intern, kind, cx);
    }

    /// Up and Down walk the files and folders, F2 renames or moves the one
    /// with focus and Delete deletes it, both behind their dialogs.
    fn drive_keys(
        path: String,
        version: Option<u32>,
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui::KeyDownEvent, &mut Window, &mut App) + 'static {
        let fixed = reserved_role(&path).is_some();
        cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
            match event.keystroke.key.as_str() {
                "down" => window.focus_next(cx),
                "up" => window.focus_prev(cx),
                "f2" if !fixed => this.act_in_drive(&path, version, false, cx),
                "delete" | "backspace" if !fixed => this.act_in_drive(&path, version, true, cx),
                _ => return,
            }
            cx.stop_propagation();
        })
    }

    /// Files in cards, [`PAGE`] at a time, under their age when `grouped`.
    fn drive_files(
        &self,
        listed: &[&InternFile],
        folder: bool,
        grouped: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let shown = &listed[..listed.len().min(PAGE * (self.intern_ui.drive.more + 1))];
        let midnight = chrono::Local::now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .and_then(|day| day.and_local_timezone(chrono::Local).earliest())
            .map_or(0, |day| day.timestamp_millis());
        let group = |file: &InternFile| age_group(file.updated_at, midnight);
        // Nothing is dated yet when everything is Earlier, so the heading
        // would say nothing.
        let named = grouped && shown.iter().any(|f| group(f) != "Earlier");
        let mut view = div().flex().flex_col().gap(px(8.0));
        for run in shown.chunk_by(|a, b| !named || group(a) == group(b)) {
            if named {
                view = view.child(parts::heading(group(run[0])));
            }
            view = view.child(self.drive_card(run, folder, theme, cx));
        }
        let left = listed.len() - shown.len();
        view.when(left > 0, |d| {
            d.child(
                div()
                    .id("intern-files-more")
                    .role(gpui::Role::Button)
                    .tab_index(0)
                    .h(px(34.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.0))
                    .cursor_pointer()
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text_muted)
                    .hover(|d| d.bg(parts::tile_fill()))
                    .child(format!("Show {} more", left.min(PAGE)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.intern_ui.drive.more += 1;
                        cx.notify();
                    })),
            )
        })
    }

    fn drive_card(
        &self,
        listed: &[&InternFile],
        folder: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        parts::card().children(
            listed
                .iter()
                .map(|file| self.drive_file(file, folder, theme, cx)),
        )
    }

    /// A file by its title, with the folder it is in when that isn't clear
    /// from the page. Its actions take the place of its age on hover.
    fn drive_file(
        &self,
        file: &InternFile,
        folder: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::file_icons::FileIconIdentity;
        let path = file.path.clone();
        let reserved = reserved_role(&path);
        let title = reserved.map_or_else(|| document_title(file), str::to_owned);
        let group = SharedString::from(format!("intern-file-{path}"));
        let button = |id: &str, glyph: &'static str, label: &'static str, delete: bool| {
            let (target, version) = (path.clone(), file.version);
            div()
                .id(SharedString::from(format!("{id}-{path}")))
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!("{label} {path}")))
                .tip(label)
                .size(px(26.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(|d| d.bg(parts::tile_hover()))
                .child(icon(glyph).size(px(13.0)).text_color(theme.text_muted))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.act_in_drive(&target, Some(version), delete, cx)
                }))
        };
        let actions = reserved.is_none().then(|| {
            div()
                .absolute()
                .right(px(-6.0))
                .top(px(5.0))
                .flex()
                .gap(px(2.0))
                .invisible()
                .group_hover(group.clone(), |d| d.visible())
                .child(button(
                    "intern-file-move",
                    icons::PEN,
                    "Rename or move",
                    false,
                ))
                .child(button(
                    "intern-file-delete",
                    icons::TRASH_BIN_MINIMALISTIC,
                    "Delete",
                    true,
                ))
        });
        let place = (folder && !parent(&path).is_empty()).then(|| file_name(parent(&path)));
        let facts = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(10.0))
            .when(actions.is_some(), |d| {
                d.group_hover(group.clone(), |d| d.invisible())
            })
            .children(place.map(|place| {
                parts::line_note(SensitiveText::new(place.to_owned()))
                    .max_w(px(110.0))
                    .truncate()
            }))
            .children(file.updated_at.map(|at| parts::line_age(short_time(at))));
        let open = path.clone();
        parts::line(format!("intern-file:{path}"))
            .group(group)
            .aria_label(SharedString::from(title.clone()))
            .child(
                crate::file_icons::icon(FileIconIdentity::file(file_name(&path)), theme.appearance)
                    .size(px(15.0))
                    .flex_none(),
            )
            .child(parts::line_title(SensitiveText::new(title)))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .h_full()
                    .min_w(px(if actions.is_some() { 44.0 } else { 0.0 }))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(facts)
                    .children(actions),
            )
            .on_key_down(Self::drive_keys(path, Some(file.version), cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.show_intern_page(InternPage::File(open.clone()), cx)
            }))
            .into_any_element()
    }

    /// The `…` of the open folder, or of the open file at `version`.
    fn drive_menu(
        &self,
        path: &str,
        version: Option<u32>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.intern_ui.drive.menu.get().is_some();
        let button = parts::tool("intern-file-menu", icons::MORE_HORIZONTAL, "More", false)
            .aria_expanded(open)
            .when(open, |d| d.bg(parts::tile_hover()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    window.prevent_default();
                    this.intern_ui.drive.menu.note_trigger_press();
                }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if this.intern_ui.drive.menu.take_press_was_open() {
                    this.close_drive_menu(cx);
                } else {
                    this.intern_ui.drive.menu.open(());
                    cx.notify();
                }
            }));
        if !open {
            return button.into_any_element();
        }
        let popup = theme.for_popup();
        let row = |id: &'static str, glyph: &'static str, label: &'static str, danger: bool| {
            let color = if danger { popup.danger } else { popup.text };
            popover::menu_row(&popup, false, id)
                .id(id)
                .debug_selector(move || id.into())
                .role(gpui::Role::MenuItem)
                .aria_label(label)
                .tab_index(0)
                .focus_visible(|s| s.bg(crate::theme::card_selected_bg()))
                .text_size(crate::typography::text_sm())
                .text_color(color)
                .py(px(5.0))
                .child(icon(glyph).size(px(14.0)).flex_none().text_color(color))
                .child(label)
        };
        let act = |delete: bool| {
            let path = path.to_owned();
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                this.close_drive_menu(cx);
                this.act_in_drive(&path, version, delete, cx)
            })
        };
        let menu = popover::popover_card(&popup)
            .w(px(200.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_drive_menu(cx)))
            .child(
                row(
                    "intern-file-menu-move",
                    icons::PEN,
                    "Rename or move…",
                    false,
                )
                .on_click(act(false)),
            )
            .when(version.is_some(), |d| {
                d.child(
                    row(
                        "intern-file-menu-history",
                        icons::HISTORY,
                        "Version history",
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_drive_menu(cx);
                        this.show_intern_page(InternPage::History, cx);
                    })),
                )
            })
            .child(
                row(
                    "intern-file-menu-delete",
                    icons::TRASH_BIN_MINIMALISTIC,
                    if version.is_some() {
                        "Delete…"
                    } else {
                        "Delete folder…"
                    },
                    true,
                )
                .on_click(act(true)),
            )
            .into_any_element();
        button
            .relative()
            .child(popover::anchored_menu_below_end(
                "intern-file-menu-card",
                menu,
                self.intern_ui.drive.menu.closing_since(),
            ))
            .into_any_element()
    }

    fn close_drive_menu(&mut self, cx: &mut Context<Self>) {
        if self.intern_ui.drive.menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.intern_ui.drive.menu);
            cx.notify();
        }
    }

    /// A Drive document in its own tab, rendered as markdown. Edit opens the
    /// document editor.
    pub(super) fn intern_document(
        &mut self,
        intern: &Intern,
        path: &str,
        files: &[InternFile],
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(file) = latest_file(files, path).cloned() else {
            if self.intern_ui.loading || self.intern_history_view() {
                return parts::hint("Loading document…").into_any_element();
            }
            // A reserved file an older Intern never wrote can be written here.
            if reserved_role(path).is_none() {
                return parts::hint("This file was moved or deleted.").into_any_element();
            }
            let file = InternFile {
                path: path.to_owned(),
                ..Default::default()
            };
            return self.intern_document_page(intern, file, None, theme, cx);
        };
        // The title already says the heading it came from.
        let text = if reserved_role(path).is_some() {
            &file.content
        } else {
            document_body(&file)
        };
        const MAX_INTERN_DOCUMENTS: usize = 64;
        self.intern_ui.documents_tick = self.intern_ui.documents_tick.wrapping_add(1);
        let tick = self.intern_ui.documents_tick;
        let tree = match self.intern_ui.documents.get_mut(path) {
            Some((version, last_used, tree)) if *version == file.version => {
                *last_used = tick;
                tree.clone()
            }
            _ => {
                let tree = std::sync::Arc::new(crate::markdown::parse_full(text));
                if !self.intern_ui.documents.contains_key(path)
                    && self.intern_ui.documents.len() >= MAX_INTERN_DOCUMENTS
                {
                    if let Some(oldest) = self
                        .intern_ui
                        .documents
                        .iter()
                        .min_by_key(|(_, (_, last_used, _))| *last_used)
                        .map(|(k, _)| k.clone())
                    {
                        self.intern_ui.documents.remove(&oldest);
                    }
                }
                self.intern_ui
                    .documents
                    .insert(path.to_owned(), (file.version, tick, tree.clone()));
                tree
            }
        };
        let options = crate::markdown::render::RenderOptions::settled(
            format!("intern-document-{path}").into(),
        );
        let body = (!text.trim().is_empty()).then(|| {
            crate::markdown::render::render_tree(&tree, &options, theme, window, &|_| None)
        });
        self.intern_document_page(intern, file, body, theme, cx)
    }

    /// A document's page: its title, where it is kept, what it is for, then
    /// its text.
    fn intern_document_page(
        &self,
        intern: &Intern,
        file: InternFile,
        body: Option<AnyElement>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let role = reserved_role(&file.path);
        let title = role.map_or_else(|| document_title(&file), str::to_owned);
        let facts = [
            Some(file.path.clone()),
            (file.version > 0).then(|| format!("Version {}", file.version)),
            file.updated_at.map(short_time),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let about = reserved_about(&file.path);
        let menu = role
            .is_none()
            .then(|| self.drive_menu(&file.path, Some(file.version), theme, cx));
        let edit = if file.content.trim().is_empty() {
            "Write"
        } else {
            "Edit"
        };
        let owner = intern.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .pt(px(8.0))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        parts::huge(SensitiveText::new(title), 28.0, 32.0)
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(
                        parts::tools()
                            .pt(px(2.0))
                            .child(tool(
                                "intern-document-edit",
                                icons::PEN,
                                edit,
                                move |this, _, _, cx| {
                                    this.open_intern_dialog(
                                        owner.clone(),
                                        Kind::File(file.clone()),
                                        cx,
                                    )
                                },
                                cx,
                            ))
                            .children(menu),
                    ),
            )
            .child(
                div()
                    .mt(px(-2.0))
                    .text_size(crate::typography::ui_rems(12.5))
                    .line_height(crate::typography::ui_rems(18.0))
                    .text_color(theme.text_faint)
                    .child(SensitiveText::new(facts)),
            )
            .children(about.map(parts::hint))
            .child(
                div()
                    .min_w_0()
                    .mt(px(6.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .map(|d| match body {
                        Some(body) => d.child(body),
                        None => d.child(parts::hint("Nothing here yet.")),
                    }),
            )
            .into_any_element()
    }

    pub(super) fn intern_history(
        &mut self,
        intern: &Intern,
        files: Vec<InternFile>,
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
        let view = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(parts::heading("File history"));
        if files.is_empty() {
            return view
                .child(parts::hint(if self.intern_ui.loading {
                    "Loading history…"
                } else {
                    "No versions yet."
                }))
                .into_any_element();
        }
        let mut files = files;
        files.sort_by(|a, b| a.path.cmp(&b.path).then(b.version.cmp(&a.version)));
        let mut rows = parts::card();
        for file in files {
            let current = *latest.get(&file.path).unwrap_or(&file.version);
            let z = intern.clone();
            let name = reserved_role(&file.path).unwrap_or(&file.path).to_owned();
            let mut facts = format!("Version {}", file.version);
            if let Some(at) = file.updated_at {
                facts = format!("{facts} · {}", short_time(at));
            }
            if file.deleted {
                facts = format!("{facts} · deleted");
            } else if current == file.version {
                facts = format!("{facts} · current");
            }
            rows = rows.child(
                div()
                    .min_h(px(36.0))
                    .px(px(parts::INSET))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_strong)
                            .child(SensitiveText::new(name)),
                    )
                    .child(parts::line_note(facts))
                    .when(current > file.version && !file.deleted, |d| {
                        d.child(action(
                            format!("intern-restore-{}-{}", file.path, file.version),
                            "Restore",
                            theme,
                            move |this, _, _, cx| {
                                this.send_intern_command(
                                    z.id.clone(),
                                    Some(z.revision),
                                    InternAction::RestoreFile {
                                        path: file.path.clone(),
                                        version: file.version,
                                        expected_version: current,
                                    },
                                    InternAfter::Stay,
                                    cx,
                                )
                            },
                            cx,
                        ))
                    }),
            );
        }
        view.child(rows).into_any_element()
    }
}

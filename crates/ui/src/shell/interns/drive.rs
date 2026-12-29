//! An Intern's Drive: who it is and what it keeps, then the files it was given.
//! Files open as pages of the panel, and History lists their versions.
use super::*;
use zuse_protocol::presentation::intern_files::{
    ABOUT_FILES, document_preview, files_under, reserved_about, reserved_role,
};

fn drive_rows(
    files: &[InternFile],
    folders: &[String],
    open: &std::collections::BTreeSet<String>,
) -> Vec<zuse_protocol::presentation::intern_files::FileRow> {
    let mut rows = zuse_protocol::presentation::intern_files::tree_rows(files, folders, open);
    rows.retain(|row| !row.reserved);
    rows
}

/// A Drive row's height, and how far each folder sets its contents in: a file
/// starts under its folder's name.
const ROW_HEIGHT: f32 = 30.0;
const ROW_INDENT: f32 = 22.0;

/// The newest version of `path`; history listings carry several.
fn latest_file<'a>(files: &'a [InternFile], path: &str) -> Option<&'a InternFile> {
    files
        .iter()
        .filter(|f| f.path == path)
        .max_by_key(|f| f.version)
}

impl Shell {
    /// The folder new files and folders go in: the selected folder, or the
    /// selected file's folder, as a path prefix.
    fn intern_tree_prefix(&self) -> String {
        let Some(selected) = &self.intern_ui.tree_selected else {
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

    /// Drive: what the Intern is and keeps, each with its first words, then the
    /// files and folders as a tree. Folders toggle, files open in their own tab.
    pub(super) fn intern_drive(
        &mut self,
        intern: &Intern,
        files: &[InternFile],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use zuse_protocol::presentation::intern_files::initially_open;
        let loaded = self.intern_ui.files_intern.as_deref() == Some(intern.id.as_str());
        if loaded && self.intern_ui.tree_intern.as_deref() != Some(intern.id.as_str()) {
            self.intern_ui.tree_intern = Some(intern.id.clone());
            self.intern_ui.tree_open = initially_open(files, &intern.folders);
            self.intern_ui.tree_selected = None;
        }
        self.intern_ui.tree_folders = intern.folders.clone();
        let focus = self
            .intern_ui
            .tree_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let rows = drive_rows(files, &intern.folders, &self.intern_ui.tree_open);
        let name = match intern.config.name.trim() {
            "" => "this Intern",
            name => name,
        };
        let mut about = div()
            .flex()
            .flex_col()
            .child(section(format!("About {name}"), theme));
        for path in ABOUT_FILES {
            about = about.child(self.intern_about_row(path, files, theme, cx));
        }
        let mut tree = div().flex().flex_col().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section("Files", theme))
                .child(self.intern_new_buttons(intern, theme, cx)),
        );
        if !loaded && files.is_empty() {
            tree = tree.child(muted("Loading files…", theme));
        } else if rows.is_empty() {
            tree = tree.child(muted(
                format!("Files you or {name} save show up here."),
                theme,
            ));
        }
        tree = tree.child(
            div()
                .id("intern-files-tree")
                .role(gpui::Role::Tree)
                .aria_label("Intern files")
                .track_focus(&focus)
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    this.intern_tree_key(event, cx)
                }))
                .mx(px(-8.0))
                .flex()
                .flex_col()
                .children(
                    rows.iter()
                        .map(|row| self.intern_file_row(intern, row, files, theme, cx)),
                ),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(about)
            .child(tree)
            .into_any_element()
    }

    /// One of the Intern's own files: its role and how it begins. One nobody
    /// wrote yet is only a quiet name.
    fn intern_about_row(
        &self,
        path: &'static str,
        files: &[InternFile],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let role = reserved_role(path).unwrap_or(path);
        let preview = latest_file(files, path).and_then(|file| document_preview(&file.content));
        let written = preview.is_some();
        div()
            .id(SharedString::from(format!("intern-about-{path}")))
            .debug_selector(move || format!("intern-about-{path}"))
            .role(gpui::Role::Button)
            .tab_index(0)
            .aria_label(if written {
                role.to_owned()
            } else {
                format!("{role}, empty")
            })
            .when(!written, |d| d.tip("Nothing here yet"))
            .mx(px(-8.0))
            .h(px(ROW_HEIGHT))
            .px(px(8.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|d| d.bg(theme.element_hover))
            .focus_visible(|d| d.bg(theme.element_hover))
            .text_size(crate::typography::ui_rems(12.5))
            .child(
                div()
                    .w(crate::typography::ui_rems(84.0))
                    .flex_none()
                    .text_color(if written {
                        theme.text
                    } else {
                        theme.text_faint
                    })
                    .child(role),
            )
            .children(preview.map(|preview| {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_muted)
                    .child(SensitiveText::new(preview))
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.show_intern_page(InternPage::File(path.into()), cx)
            }))
            .into_any_element()
    }

    /// New file and New folder, which start in the selected folder.
    fn intern_new_buttons(
        &self,
        intern: &Intern,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (file, folder) = (intern.clone(), intern.clone());
        div()
            .mr(px(-5.0))
            .flex()
            .gap(px(2.0))
            .child(heading_button(
                "intern-new-document",
                icons::DOCUMENT_ADD,
                "New file",
                theme,
                move |this, _, _, cx| {
                    let new = InternFile {
                        path: this.intern_tree_prefix(),
                        ..Default::default()
                    };
                    this.open_intern_dialog(file.clone(), Kind::File(new), cx)
                },
                cx,
            ))
            .child(heading_button(
                "intern-new-folder",
                icons::FOLDER_ADD,
                "New folder",
                theme,
                move |this, _, _, cx| {
                    let path = this.intern_tree_prefix();
                    this.open_intern_dialog(folder.clone(), Kind::Folder(path), cx)
                },
                cx,
            ))
            .into_any_element()
    }

    /// The file tree's keys, like the workspace explorer: Up and Down move
    /// the selection, Right opens a folder or steps into it, Left closes it
    /// or steps out, Enter opens a file or toggles a folder, F2 renames or
    /// moves and Delete deletes, both behind their dialogs.
    fn intern_tree_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        use zuse_protocol::presentation::intern_files::{TreeKey, tree_key};
        let Some(intern) = self.selected_intern(cx) else {
            return;
        };
        let files = self.intern_ui.files.clone();
        let rows = drive_rows(&files, &intern.folders, &self.intern_ui.tree_open);
        let Some(action) = tree_key(
            &rows,
            self.intern_ui.tree_selected.as_deref(),
            event.keystroke.key.as_str(),
        ) else {
            return;
        };
        cx.stop_propagation();
        match action {
            TreeKey::Select(key) => self.intern_ui.tree_selected = Some(key),
            TreeKey::Expand(path) => {
                self.intern_ui.tree_open.insert(path);
            }
            TreeKey::Collapse(path) => {
                self.intern_ui.tree_open.remove(&path);
            }
            TreeKey::Open(path) => return self.show_intern_page(InternPage::File(path), cx),
            TreeKey::Move(row) | TreeKey::Delete(row) => {
                let delete = matches!(event.keystroke.key.as_str(), "delete" | "backspace");
                let kind =
                    super::super::intern_forms::file_action(&row, &files, &intern.folders, delete);
                return self.open_intern_dialog(intern, kind, cx);
            }
        }
        cx.notify();
    }

    fn intern_file_row(
        &self,
        intern: &Intern,
        row: &zuse_protocol::presentation::intern_files::FileRow,
        files: &[InternFile],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::file_icons::FileIconIdentity;
        let key = row.key();
        let group = SharedString::from(format!("intern-file-{key}"));
        let selected = self.intern_ui.tree_selected.as_deref() == Some(key.as_str());
        let path = row.path.clone();
        let folder = row.folder;
        let inside = (folder && !row.expanded)
            .then(|| files_under(files, &row.path).len())
            .filter(|count| *count > 0);
        let trailing = |id: &str, glyph: &'static str, tip: &'static str, delete: bool| {
            let intern = intern.clone();
            let kind = super::super::intern_forms::file_action(row, files, &intern.folders, delete);
            div()
                .id(SharedString::from(format!("{id}-{}", row.path)))
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!("{tip} {}", row.path)))
                .tip(tip)
                .size(px(22.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .cursor_pointer()
                .hover(|d| d.bg(theme.element_hover))
                .child(icon(glyph).size(px(13.0)).text_color(theme.text_muted))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_intern_dialog(intern.clone(), kind.clone(), cx)
                }))
        };
        // Beside the pointer, or on the row the keyboard is on.
        let actions = div()
            .flex_none()
            .flex()
            .gap(px(2.0))
            .when(!selected, |d| {
                d.invisible().group_hover(group.clone(), |d| d.visible())
            })
            .child(trailing(
                "intern-file-move",
                icons::PEN,
                "Rename or move",
                false,
            ))
            .child(trailing(
                "intern-file-delete",
                icons::TRASH_BIN_MINIMALISTIC,
                "Delete",
                true,
            ));
        div()
            .id(SharedString::from(format!("intern-file-row-{key}")))
            .group(group)
            .role(gpui::Role::TreeItem)
            .aria_label(SharedString::from(row.path.clone()))
            .aria_selected(selected)
            .when(folder, |d| d.aria_expanded(row.expanded))
            .debug_selector({
                let key = key.clone();
                move || format!("intern-file:{key}")
            })
            .h(px(ROW_HEIGHT))
            .w_full()
            .pl(px(8.0 + row.depth as f32 * ROW_INDENT))
            .pr(px(4.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .text_size(crate::typography::ui_rems(12.5))
            .when(selected, |d| d.bg(crate::theme::wash(0.08)))
            .when(!selected, |d| d.hover(|s| s.bg(theme.element_hover)))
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
                    .into_any_element()
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text)
                    .child(SensitiveText::new(row.name.clone())),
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
            .child(actions)
            .children(inside.map(|count| {
                div()
                    .flex_none()
                    .pr(px(5.0))
                    .text_size(crate::typography::ui_rems(11.5))
                    .text_color(theme.text_faint)
                    .child(count.to_string())
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(focus) = &this.intern_ui.tree_focus {
                    focus.focus(window, cx);
                }
                this.intern_ui.tree_selected = Some(key.clone());
                if folder {
                    if !this.intern_ui.tree_open.remove(&path) {
                        this.intern_ui.tree_open.insert(path.clone());
                    }
                    cx.notify();
                } else {
                    this.show_intern_page(InternPage::File(path.clone()), cx);
                }
            }))
            .into_any_element()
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
                return muted("Loading document…", theme).into_any_element();
            }
            // A reserved file an older Intern never wrote can be written here.
            if reserved_role(path).is_none() {
                return muted("This file was moved or deleted.", theme).into_any_element();
            }
            let file = InternFile {
                path: path.to_owned(),
                ..Default::default()
            };
            return self.intern_document_page(intern, file, None, theme, cx);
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
                let tree = std::sync::Arc::new(crate::markdown::parse_full(&file.content));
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
        let body = (!file.content.trim().is_empty()).then(|| {
            crate::markdown::render::render_tree(&tree, &options, theme, window, &|_| None)
        });
        self.intern_document_page(intern, file, body, theme, cx)
    }

    /// A document's page: its name, where it is kept and Edit, what it is for,
    /// then its text.
    fn intern_document_page(
        &self,
        intern: &Intern,
        file: InternFile,
        body: Option<AnyElement>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (folder, name) = file
            .path
            .rsplit_once('/')
            .map_or((None, file.path.as_str()), |(folder, name)| {
                (Some(folder), name)
            });
        let role = reserved_role(&file.path);
        let version = (file.version > 0).then(|| format!("Version {}", file.version));
        let place = role.map(|_| name).or(folder);
        let detail = place
            .map(str::to_owned)
            .into_iter()
            .chain(version)
            .collect::<Vec<_>>()
            .join("  ·  ");
        let title = role.unwrap_or(name).to_owned();
        let written = body.is_some();
        let about = reserved_about(&file.path);
        let owner = intern.clone();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::typography::ui_rems(16.0))
                                    .line_height(crate::typography::ui_rems(22.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text_strong)
                                    .child(SensitiveText::new(title)),
                            )
                            .child(
                                div()
                                    .mt(px(2.0))
                                    .truncate()
                                    .text_size(crate::typography::ui_rems(12.0))
                                    .text_color(theme.text_faint)
                                    .child(SensitiveText::new(detail)),
                            ),
                    )
                    .child(
                        crate::card::pill_button("intern-document-edit", theme)
                            .child(if written { "Edit" } else { "Write" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_intern_dialog(owner.clone(), Kind::File(file.clone()), cx)
                            })),
                    ),
            )
            .children(about.map(|about| {
                div()
                    .mt(px(10.0))
                    .text_size(crate::typography::ui_rems(12.5))
                    .line_height(crate::typography::ui_rems(18.0))
                    .text_color(theme.text_muted)
                    .child(about)
            }))
            .child(
                div()
                    .min_w_0()
                    .mt(px(20.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .map(|d| match body {
                        Some(body) => d.child(body),
                        None => d.text_color(theme.text_faint).child("Nothing here yet."),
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
        let mut view = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(section("Document versions", theme));
        if files.is_empty() {
            view = view.child(muted(
                if self.intern_ui.loading {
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
            let z = intern.clone();
            view = view.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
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
                            .child(SensitiveText::new(file.path.clone())),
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
        view.into_any_element()
    }
}

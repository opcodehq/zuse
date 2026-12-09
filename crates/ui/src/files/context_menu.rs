//! Tree menus share the editor's popup surface, positioning and dismissal.
use super::*;
use crate::{icons, popover, theme::Theme};
use gpui::{ClipboardItem, KeyDownEvent, MouseButton};
use mutations::WorkspaceInteractionOrigin;

pub(super) struct TreeContextMenu {
    /// Selection roots in visible order; one entry for a plain right-click.
    pub paths: Vec<String>,
    pub origin: WorkspaceInteractionOrigin,
    pub position: Point<Pixels>,
    pub active: usize,
    /// The keyboard has moved the cursor; until then no row is highlighted,
    /// so a pointer-opened menu shows only the hovered row.
    pub keyed: bool,
}

fn absolute_workspace_path(root: &str, relative: &str) -> String {
    // Interpret the owning host's path, not the desktop's OS. PathBuf::join
    // would mix separators when viewing a Windows workspace from Linux/macOS.
    let bytes = root.as_bytes();
    let windows = root.starts_with("\\\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'));
    if windows {
        format!(
            "{}\\{}",
            root.trim_end_matches(['/', '\\']).replace('/', "\\"),
            relative.replace('/', "\\")
        )
    } else {
        format!("{}/{}", root.trim_end_matches('/'), relative)
    }
}

/// The tree menu's rows, in order.
const TREE_MENU_ROWS: usize = 6;
const MENU_REVEAL: usize = 4;
const MENU_SHOW_HIDDEN: usize = 5;

/// The platform's file manager, as its "Reveal in …" row names it.
fn file_manager_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else if cfg!(windows) {
        "Reveal in File Explorer"
    } else {
        "Reveal in Files"
    }
}

impl FilesSurface {
    /// The workspace lives on this computer, so its paths open locally.
    fn workspace_is_local(&self) -> bool {
        self.request_context
            .as_ref()
            .is_some_and(|context| context.target_device_id.is_none())
    }

    pub(super) fn open_tree_context_menu(
        &mut self,
        path: String,
        position: Point<Pixels>,
        // Opened from the keyboard: the first row starts highlighted, as
        // Enter acts on it. A pointer opening highlights nothing until hover
        // or the arrow keys.
        keyed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(origin) = self.interaction_origin(cx) else {
            return;
        };
        if self.tree.node(&path).is_none() {
            return;
        }
        // Like other explorers, a right-click inside the selection keeps it.
        if !self.tree.is_selected(&path) {
            self.tree.select(path.clone());
        }
        let paths = self.tree_action_paths();
        self.tree_focus.focus(window, cx);
        self.close_editor_context_menu(cx);
        self.tree_context_menu.open(TreeContextMenu {
            paths,
            origin,
            position,
            active: 0,
            keyed,
        });
        cx.notify();
    }

    /// What keyboard and menu actions apply to: the selection roots when the
    /// cursor is part of the selection, otherwise the cursor alone.
    pub(super) fn tree_action_paths(&self) -> Vec<String> {
        match self.tree.selected() {
            Some(cursor) if self.tree.is_selected(cursor) => self.tree.selection_roots(),
            Some(cursor) => vec![cursor.to_string()],
            None => Vec::new(),
        }
    }

    fn tree_menu_enabled(&self, paths: &[String], action: usize, cx: &gpui::App) -> bool {
        match action {
            0 | 1 | MENU_SHOW_HIDDEN => true,
            2 => paths.len() == 1 && self.can_mutate_tree_entry(&paths[0], false, cx),
            MENU_REVEAL => paths.len() == 1 && self.workspace_is_local(),
            _ => paths
                .iter()
                .all(|path| self.can_mutate_tree_entry(path, true, cx)),
        }
    }

    pub(super) fn close_tree_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.tree_context_menu.begin_close() {
            popover::reap_popup(cx, |files: &mut Self| &mut files.tree_context_menu);
            cx.notify();
        }
    }

    pub(super) fn tree_menu_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.tree_context_menu.is_open() {
            return false;
        }
        match popover::classify_key(
            &event.keystroke.key,
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        ) {
            popover::MenuKey::Escape => self.close_tree_context_menu(cx),
            key @ (popover::MenuKey::Up | popover::MenuKey::Down) => {
                if let Some(menu) = self.tree_context_menu.as_open() {
                    let mut next = menu.active;
                    for _ in 0..TREE_MENU_ROWS {
                        next = popover::menu_step(
                            Some(next),
                            TREE_MENU_ROWS,
                            if matches!(key, popover::MenuKey::Up) {
                                -1
                            } else {
                                1
                            },
                        )
                        .unwrap_or(0);
                        if self.tree_menu_enabled(&menu.paths, next, cx) {
                            break;
                        }
                    }
                    let menu = self.tree_context_menu.open_mut().unwrap();
                    menu.active = next;
                    menu.keyed = true;
                    cx.notify();
                }
            }
            popover::MenuKey::Enter => {
                if let Some(menu) = self.tree_context_menu.as_open() {
                    self.dispatch_tree_menu(menu.active, window, cx);
                }
            }
            _ => {}
        }
        window.prevent_default();
        cx.stop_propagation();
        true
    }

    fn dispatch_tree_menu(&mut self, action: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.tree_context_menu.as_open() else {
            return;
        };
        let paths = menu.paths.clone();
        let origin = menu.origin.clone();
        if !self.accepts_origin(&origin, cx) || !self.tree_menu_enabled(&paths, action, cx) {
            self.close_tree_context_menu(cx);
            return;
        }
        let Some(entries) = paths
            .iter()
            .map(|path| {
                let node = self.tree.node(path)?;
                Some((
                    path.clone(),
                    node.entry.kind == zuse_protocol::WorkspaceEntryKind::Directory,
                ))
            })
            .collect::<Option<Vec<_>>>()
        else {
            self.close_tree_context_menu(cx);
            return;
        };
        self.close_tree_context_menu(cx);
        match action {
            0 => {
                for (path, is_directory) in entries {
                    cx.emit(FilesEvent::AddToChat {
                        path,
                        is_directory,
                        origin: origin.clone(),
                    });
                }
            }
            1 => {
                let text = paths
                    .iter()
                    .map(|path| absolute_workspace_path(&origin.context.cwd, path))
                    .collect::<Vec<_>>()
                    .join("\n");
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.tree_focus.focus(window, cx);
            }
            2 => self.begin_tree_rename(paths[0].clone(), window, cx),
            3 => self.begin_tree_delete(paths, window, cx),
            MENU_REVEAL => {
                let path = absolute_workspace_path(&origin.context.cwd, &paths[0]);
                cx.reveal_path(std::path::Path::new(&path));
            }
            MENU_SHOW_HIDDEN => {
                self.toggle_ignored(cx);
                self.tree_focus.focus(window, cx);
            }
            _ => {}
        }
    }

    pub(super) fn render_tree_context_menu(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let menu = self.tree_context_menu.get()?;
        let theme = theme.for_popup();
        let count = menu.paths.len();
        let delete_label = if count > 1 {
            format!("Delete {count} items…")
        } else {
            "Delete…".into()
        };
        let mut card = popover::popover_card(&theme)
            .w(px(188.0))
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_tree_context_menu(cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let include_ignored = self.tree.include_ignored();
        for (index, (label, icon_path)) in [
            ("Add to chat".to_string(), icons::CHAT_ROUND_LINE),
            (
                if count > 1 { "Copy paths" } else { "Copy path" }.to_string(),
                icons::COPY,
            ),
            ("Rename…".to_string(), icons::PEN),
            (delete_label, icons::TRASH_BIN_MINIMALISTIC),
            (file_manager_label().to_string(), icons::FOLDER_OPEN),
            (
                if include_ignored {
                    "Hide hidden files"
                } else {
                    "Show hidden files"
                }
                .to_string(),
                if include_ignored {
                    icons::EYE_CLOSED
                } else {
                    icons::EYE
                },
            ),
        ]
        .into_iter()
        .enumerate()
        {
            if index == 2 || index == MENU_REVEAL {
                card = card.child(popover::menu_separator());
            }
            let enabled = self.tree_menu_enabled(&menu.paths, index, cx);
            card = card.child(
                popover::menu_row_nav(
                    &theme,
                    false,
                    menu.keyed && menu.active == index,
                    format!("tree-menu-{index}"),
                )
                .id(gpui::SharedString::from(format!("tree-menu-{index}")))
                .gap(px(8.0))
                .py(px(5.0))
                .role(gpui::Role::MenuItem)
                .aria_label(label.clone())
                .when(index == 3, |row| row.text_color(theme.danger))
                .when(index == 1, |row| {
                    row.anchored_tooltip(crate::tooltip::Placement::Below, move |_, cx| {
                        cx.new(|_| preview::FileEditorTooltip {
                            text: if count > 1 {
                                "Copy full paths, one per line"
                            } else {
                                "Copy full path"
                            }
                            .into(),
                        })
                        .into()
                    })
                })
                .when(!enabled, |el| el.opacity(0.38).cursor_default())
                .when(enabled, |el| {
                    el.on_click(cx.listener(move |this, _, window, cx| {
                        this.dispatch_tree_menu(index, window, cx)
                    }))
                })
                .child(
                    icons::icon(icon_path)
                        .size(px(14.0))
                        .flex_none()
                        .text_color(if index == 3 {
                            theme.danger
                        } else {
                            theme.text_muted
                        }),
                )
                .child(label),
            );
        }
        Some(popover::menu_at(
            "tree-context-menu",
            menu.position,
            card.into_any_element(),
            self.tree_context_menu.closing_since(),
        ))
    }
}

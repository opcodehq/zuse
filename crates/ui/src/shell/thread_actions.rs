use super::*;
use zuse_viewport::input::{Submitted, TextInput};

pub(super) struct CloudThreadRename {
    target: crate::state::CloudTarget,
    input: Entity<TextInput>,
    _submit: Subscription,
}

/// Width of a sidebar thread's "…" menu.
pub(super) const SIDEBAR_ACTIONS_MENU_WIDTH: f32 = 176.0;
/// Space between the "…" button and the menu below it.
const SIDEBAR_ACTIONS_MENU_OFFSET: f32 = 4.0;

impl Shell {
    pub(super) fn render_sidebar_row_actions(
        &self,
        on: &RowComputer,
        id: &str,
        archived: bool,
        menu_target: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = id.to_owned();
        let row_id = format!("chat-{id}");
        let cloud = RowId::parse(&id).is_cloud();
        let archive_allowed =
            !cloud || (!archived && on.state.read(cx).cloud_organization_id().is_none());
        let activity_target =
            (self.sidebar_activity() && !archived && on.state.read(cx).attention_supported())
                .then(|| self.attention_target_for_row(on, &id, cx))
                .flatten();
        let quiet = activity_target.as_ref().is_some_and(|target| {
            on.state
                .read(cx)
                .attention_policy(target)
                .is_some_and(|policy| policy.quiet(Utc::now()))
        });
        let action = |suffix: &str, glyph: &'static str, label: &'static str| {
            let selector = format!("chat-{suffix}-{id}");
            div()
                .id(SharedString::from(format!("{row_id}-{suffix}")))
                .debug_selector(move || selector.clone())
                .role(gpui::Role::Button)
                .aria_label(label)
                .tip_above(label)
                .cursor_pointer()
                .size(px(SIDEBAR_ROW_ACTION_SIZE))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .hover(|style| style.bg(crate::theme::wash(0.10)))
                .child(icon(glyph).size(px(13.)).text_color(theme.text_muted))
        };
        let archive_button = (activity_target.is_none() && archive_allowed).then(|| {
            let id = id.clone();
            let computer = on.key.clone();
            action(
                "archive",
                if archived {
                    icons::ARCHIVE_UP_MINIMALISTIC
                } else {
                    icons::ARCHIVE_MINIMALISTIC
                },
                if archived { "Unarchive" } else { "Archive" },
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.chat_hover_resync = true;
                let id = id.clone();
                this.on_row_computer(&computer, cx, |this, on, cx| {
                    this.set_chat_archived(on, id, !archived, cx)
                });
            }))
        });
        let more_button = {
            let press_id = id.clone();
            let id = id.clone();
            let computer = on.key.clone();
            let anchor = self.sidebar_more_anchor.clone();
            action("more", icons::MORE_HORIZONTAL, "More actions")
                .relative()
                // Where the button is, so the menu opens under it.
                .child(
                    gpui::canvas(
                        move |bounds, _, _| anchor.set(Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .aria_expanded(menu_target && self.chat_menu.is_open())
                .when(menu_target, |el| el.bg(crate::theme::wash(0.10)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        window.prevent_default();
                        this.chat_menu.note_trigger_press_matching(|menu| {
                            menu.sidebar_actions && menu.chat_id == press_id
                        });
                        cx.stop_propagation();
                    }),
                )
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    cx.stop_propagation();
                    if this.chat_menu.take_press_was_open() {
                        this.close_chat_menu(cx);
                        return;
                    }
                    let position = this.sidebar_actions_menu_position(event.position());
                    this.open_row_menu(
                        &computer,
                        id.clone(),
                        position,
                        ChatMenuPage::Root,
                        true,
                        cx,
                    );
                }))
        };
        let attention_buttons = activity_target.map(|target| {
            let snooze_id = id.clone();
            let snooze_computer = on.key.clone();
            let attention_computer = on.key.clone();
            div()
                .flex()
                .gap(px(SIDEBAR_ROW_ACTION_GAP))
                .when(!quiet, |el| {
                    el.child(
                        action("snooze", icons::CLOCK_CIRCLE, "Snooze")
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                let position = this.sidebar_actions_menu_position(event.position());
                                this.open_row_menu(
                                    &snooze_computer,
                                    snooze_id.clone(),
                                    position,
                                    ChatMenuPage::Snooze,
                                    true,
                                    cx,
                                );
                            })),
                    )
                })
                .child(
                    action(
                        if quiet { "wake" } else { "settle" },
                        if quiet {
                            icons::ARROW_UP_RIGHT
                        } else {
                            icons::CHECK_CIRCLE
                        },
                        if quiet { "Wake" } else { "Settle" },
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let target = target.clone();
                        this.on_row_computer(&attention_computer, cx, |this, on, cx| {
                            this.change_attention(
                                on,
                                target,
                                if quiet {
                                    zuse_protocol::AttentionRequest::Active
                                } else {
                                    zuse_protocol::AttentionRequest::Settled
                                },
                                cx,
                            )
                        });
                    })),
                )
        });
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(SIDEBAR_ROW_ACTION_GAP))
            .children(attention_buttons)
            .children(archive_button)
            .child(more_button)
            .into_any_element()
    }

    /// Opens the actions menu under the "…" button, right edges aligned;
    /// falls back to the pointer before the button has been drawn.
    pub(super) fn sidebar_actions_menu_position(&self, pointer: Point<Pixels>) -> Point<Pixels> {
        let (right, bottom) = self
            .sidebar_more_anchor
            .get()
            .filter(|bounds| bounds.contains(&pointer))
            .map_or((pointer.x, pointer.y), |bounds| {
                (bounds.right(), bounds.bottom())
            });
        gpui::point(
            (right - px(SIDEBAR_ACTIONS_MENU_WIDTH)).max(px(8.)),
            bottom + px(SIDEBAR_ACTIONS_MENU_OFFSET),
        )
    }

    pub(super) fn render_sidebar_thread_actions(
        &self,
        on: &RowComputer,
        id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let pinned = self.active_sidebar_pins(on, cx).iter().any(|pin| pin == id);
        let actions = [
            ("pin", if pinned { "Unpin" } else { "Pin" }, icons::PIN),
            ("share", "Share", icons::BROWSER_LINK),
            ("new-tab", "Open in new tab", icons::ARROW_UP_RIGHT),
            ("rename", "Rename", icons::PEN),
            ("archive", "Move to archive", icons::ARCHIVE_MINIMALISTIC),
            ("delete", "Delete", icons::TRASH_BIN_MINIMALISTIC),
        ];
        let mut rows = Vec::with_capacity(actions.len() + 6);
        let id_for_attention = id.to_owned();
        let archive_available =
            !RowId::parse(id).is_cloud() || on.state.read(cx).cloud_organization_id().is_none();
        for (action, label, glyph) in actions {
            if action == "archive" && !archive_available {
                continue;
            }
            let destructive = action == "delete";
            if destructive {
                rows.push(popover::menu_separator().into_any_element());
            }
            let id = id.to_owned();
            let computer = on.key.clone();
            let key = SharedString::from(format!("chat-menu-{action}"));
            rows.push(
                popover::menu_row(theme, false, key.clone())
                    .id(key.clone())
                    .debug_selector(move || key.to_string())
                    .role(gpui::Role::MenuItem)
                    // Compact rows: the sidebar menu is a quick list, not a dialog.
                    .py(px(4.))
                    .gap(px(8.))
                    .text_size(crate::typography::text_xs())
                    .when(destructive, |row| row.text_color(theme.danger))
                    .child(icon(glyph).size(px(14.)).text_color(if destructive {
                        theme.danger
                    } else {
                        theme.text_muted
                    }))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_chat_menu(cx);
                        let Some(on) = &this.row_computer(&computer) else {
                            return;
                        };
                        match action {
                            "pin" => this.set_chat_pinned(on, id.clone(), !pinned, cx),
                            "share" => {
                                this.copy_zuse_conversation_link(on, &id, cx);
                            }
                            "new-tab" => {
                                let id = id.clone();
                                this.focus_row_computer(on, cx);
                                this.on_chat_surface(on, cx, move |surface, cx| {
                                    surface.open_sidebar_thread_tab(id, cx)
                                });
                            }
                            "rename" => {
                                if let Some(workspace) = RowId::parse(&id).workspace() {
                                    this.open_cloud_thread_rename(workspace, window, cx);
                                } else {
                                    this.open_rename_chat(on, id.clone(), cx);
                                }
                            }
                            "archive" => this.set_chat_archived(on, id.clone(), true, cx),
                            "delete" => {
                                this.delete_confirm = Some((on.key.clone(), id.clone()));
                                cx.notify();
                            }
                            _ => unreachable!(),
                        }
                    }))
                    .into_any_element(),
            );
            // Attention controls sit just above the destructive group.
            if action == "archive" || (action == "rename" && !archive_available) {
                rows.extend(self.render_attention_menu_rows(on, &id_for_attention, theme, cx));
            }
        }
        rows
    }
}

impl ChatSurface {
    pub(super) fn current_sidebar_thread(&self, cx: &App) -> Option<String> {
        if let Some(view) = self.chat.front.cloud() {
            return Some(RowId::cloud_key(&view.read(cx).target.workspace));
        }
        self.state
            .read(cx)
            .selected_chat_row()
            .map(|chat| chat.thread_id().to_owned())
    }
}

impl Shell {
    fn select_sidebar_thread(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(workspace) = RowId::parse(&id).workspace() {
            // Preserve an already open conversation when returning to a tab.
            if self.current_sidebar_thread(cx).as_deref() == Some(id.as_str()) {
                self.activate_main_tab(None, cx);
            } else {
                self.open_cloud_workspace(workspace, cx);
            }
        } else {
            self.open_chat(id, cx);
        }
    }

    fn open_sidebar_thread_tab(&mut self, id: String, cx: &mut Context<Self>) {
        for tab in self
            .current_sidebar_thread(cx)
            .into_iter()
            .chain([id.clone()])
        {
            if !self.sidebar_thread_tabs.contains(&tab) {
                self.sidebar_thread_tabs.push(tab);
            }
        }
        self.select_sidebar_thread(id, cx);
    }

    fn sidebar_thread_tab_title<'a>(
        &'a self,
        id: &str,
        cx: &'a App,
    ) -> Option<(&'a str, &'static str)> {
        let state = self.state.read(cx);
        if let Some(workspace) = RowId::parse(id).workspace() {
            let row = state.cloud_sidebar_workspace(workspace, cx)?;
            Some((
                row["title"].as_str().unwrap_or("Cloud chat"),
                icons::DITHER_CLOUD,
            ))
        } else {
            let chat = state
                .chats
                .iter()
                .find(|chat| chat.id == id && !chat.archived)?;
            Some((
                chat.title.as_deref().unwrap_or("New session"),
                icons::CHAT_ROUND_LINE,
            ))
        }
    }

    pub(super) fn can_close_sidebar_thread_tab(&self, id: &str, cx: &App) -> bool {
        self.sidebar_thread_tabs.iter().any(|tab| tab == id)
            && self
                .sidebar_thread_tabs
                .iter()
                .any(|tab| tab != id && self.sidebar_thread_tab_title(tab, cx).is_some())
    }

    pub(super) fn close_sidebar_thread_tab(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let active = self.current_sidebar_thread(cx).as_deref() == Some(id);
        let Some(index) = self.sidebar_thread_tabs.iter().position(|tab| tab == id) else {
            return false;
        };
        let next = active
            .then(|| {
                let (before, after) = self.sidebar_thread_tabs.split_at(index);
                after
                    .iter()
                    .skip(1)
                    .chain(before.iter().rev())
                    .find(|tab| self.sidebar_thread_tab_title(tab, cx).is_some())
                    .cloned()
            })
            .flatten();
        self.sidebar_thread_tabs.remove(index);
        if let Some(next) = next {
            self.select_sidebar_thread(next, cx);
        }
        cx.notify();
        !active || self.current_sidebar_thread(cx).as_deref() != Some(id)
    }

    pub(super) fn sidebar_thread_tab_chips(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let active = self.current_sidebar_thread(cx);
        self.sidebar_thread_tabs
            .iter()
            .filter(|id| Some(id.as_str()) != active.as_deref())
            .filter_map(|id| {
                let (title, glyph) = self.sidebar_thread_tab_title(id, cx)?;
                let key = SharedString::from(format!("sidebar-thread-tab-{id}"));
                let open = id.clone();
                let close = id.clone();
                Some(
                    tabs::conversation_tab_chip(key.clone(), title.to_owned().into(), false, theme)
                        .group(key.clone())
                        .debug_selector({
                            let key = key.clone();
                            move || key.to_string()
                        })
                        .child(
                            icon(glyph)
                                .size(px(14.))
                                .flex_none()
                                .text_color(theme.text_muted),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(title.to_owned()))
                        .child(
                            tabs::tab_close_button(
                                "close-sidebar-thread-tab".into(),
                                "Close tab",
                                false,
                                key,
                                theme,
                            )
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.close_sidebar_thread_tab(&close, cx);
                                },
                            )),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_sidebar_thread(open.clone(), cx)
                        }))
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn sidebar_cloud_thread(
        &self,
        workspace: &str,
        cx: &App,
    ) -> Option<(crate::state::CloudTarget, serde_json::Value)> {
        let row = self.cloud_sidebar_row(workspace, cx)?;
        Some((self.cloud_row_target(&row, cx)?, row.raw))
    }

    fn open_cloud_thread_rename(
        &mut self,
        workspace: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((target, row)) = self.sidebar_cloud_thread(workspace, cx) else {
            return;
        };
        let title = row["title"].as_str().unwrap_or_default().to_owned();
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Chat name", window, cx);
            input.set_value(title, cx);
            input
        });
        window.focus(&input.focus_handle(cx), cx);
        let submit = cx.subscribe(&input, |this, _, _: &Submitted, cx| {
            this.submit_cloud_thread_rename(cx);
        });
        self.cloud_thread_rename = Some(CloudThreadRename {
            target,
            input,
            _submit: submit,
        });
        cx.notify();
    }

    fn submit_cloud_thread_rename(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &self.cloud_thread_rename else {
            return;
        };
        let title = dialog.input.read(cx).value(cx).trim().to_owned();
        if title.is_empty() {
            return;
        }
        let target = dialog.target.clone();
        if title.chars().count() > 200 || title.chars().any(char::is_control) {
            self.show_notice(
                crate::toast::ToastKind::Info,
                "Enter a single-line name of up to 200 characters.",
                cx,
            );
            return;
        }
        self.cloud_thread_rename = None;
        cx.spawn(async move |this, cx| {
            let result = target
                .controller
                .client()
                .call_scoped(
                    methods::CLOUD_WORKSPACE_RENAME,
                    serde_json::json!({
                        "workspaceId": target.workspace,
                        "expectedAccountId": target.subject,
                        "expectedOrganizationId": target.organization,
                        "title": title,
                    }),
                )
                .await
                .and_then(|value| {
                    if value["accountId"] == target.subject
                        && value["organizationId"].as_str() == target.organization.as_deref()
                        && value["workspace"]["workspaceId"] == target.workspace
                        && value["workspace"]["renamedTitle"] == title
                    {
                        Ok(value)
                    } else {
                        Err(zuse_rpc::RpcError::Failed(
                            "The new name could not be verified.".into(),
                        ))
                    }
                });
            this.update(cx, |shell, cx| {
                match result {
                    Ok(value) => shell.state.update(cx, |state, cx| {
                        state.set_cloud_sidebar_title(&target, &value["workspace"], cx);
                    }),
                    Err(error) => shell.show_notice(
                        crate::toast::ToastKind::Error,
                        format!("Couldn’t rename this cloud chat. {error}"),
                        cx,
                    ),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_cloud_thread_rename(
        &self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.cloud_thread_rename.as_ref()?;
        let theme = Theme::of(cx).for_popup();
        let card = popover::dialog_card(&theme)
            .id("rename-cloud-thread")
            .child(popover::dialog_title(&theme, "Rename chat"))
            .child(popover::dialog_field(
                dialog.input.clone().into_any_element(),
            ))
            .child(
                popover::dialog_footer(&theme)
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "rename-cloud-cancel")
                            .id("rename-cloud-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cloud_thread_rename = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        popover::btn_primary(&theme, "Rename")
                            .id("rename-cloud-confirm")
                            .on_click(
                                cx.listener(|this, _, _, cx| this.submit_cloud_thread_rename(cx)),
                            ),
                    ),
            )
            .into_any_element();
        Some(popover::modal("rename-cloud-thread-dialog", viewport, card))
    }

    pub(super) fn delete_cloud_sidebar_thread(&mut self, workspace: &str, cx: &mut Context<Self>) {
        if self.deleting_chat {
            return;
        }
        let Some((target, _)) = self.sidebar_cloud_thread(workspace, cx) else {
            return;
        };
        let id = RowId::cloud_key(workspace);
        let command = self
            .cloud_delete_commands
            .entry(id.clone())
            .or_insert_with(|| uuid::Uuid::new_v4().to_string())
            .clone();
        self.deleting_chat = true;
        cx.spawn(async move |this, cx| {
            let result = target
                .delete_session(&target.initial_session, &command)
                .await;
            this.update(cx, |shell, cx| {
                shell.deleting_chat = false;
                match result {
                    Ok(_) => {
                        shell.cloud_delete_commands.remove(&id);
                        shell.sidebar_thread_tabs.retain(|tab| tab != &id);
                        if shell.delete_confirm.as_ref().map(|(_, chat)| chat) == Some(&id) {
                            shell.delete_confirm = None;
                        }
                        shell.state.update(cx, |state, cx| {
                            if state.cloud_user_id() == Some(target.subject.as_str())
                                && state.cloud_organization_id() == target.organization.as_deref()
                            {
                                if let Some(archive) =
                                    state.begin_cloud_sidebar_archive(&target.workspace, cx)
                                {
                                    archive.settle(true, cx);
                                }
                                state.retry_cloud_sidebar(cx);
                                cx.notify();
                            }
                        });
                        if shell.chat(cx).front.cloud().is_some_and(|view| {
                            let view = view.read(cx);
                            view.target.workspace == target.workspace
                                && view.target.subject == target.subject
                                && view.target.organization == target.organization
                        }) {
                            shell.open_new_session(None, cx);
                        }
                    }
                    Err(error) => shell.show_notice(
                        crate::toast::ToastKind::Error,
                        format!("Couldn’t delete this cloud chat. {error}"),
                        cx,
                    ),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn current_sidebar_thread(&self, cx: &App) -> Option<String> {
        self.chat_surface.read(cx).current_sidebar_thread(cx)
    }
}

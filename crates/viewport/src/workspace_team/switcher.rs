//! The sidebar's workspace switcher: a badge at the bottom-left and the menu
//! it opens upward — who is signed in, invitations waiting, every workspace,
//! then create, invite, settings and plan.
use super::dialogs::Dialogs;
use super::style::{avatar, person, role_label};
use super::*;
use crate::cloud_settings::kit;
use crate::onboarding::look;

/// Account context the sidebar host lends the footer switcher.
#[derive(Clone, Default)]
pub struct AccountMenu {
    /// Second line under the workspace name, usually the signed-in person.
    pub identity: Option<SharedString>,
    /// Shown at the top of the menu.
    pub email: Option<SharedString>,
    /// Plan entry: label and the host action it runs (checkout or plan settings).
    pub plan: Option<(SharedString, std::rc::Rc<dyn Fn(&mut Window, &mut App)>)>,
    /// Highlights the plan entry as an upgrade.
    pub upgrade: bool,
    /// Draw the control as a square icon, for a narrow icon column.
    pub stacked: bool,
}

/// A small caption inside the menu ("Workspaces").
fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .px(px(8.))
        .pt(px(4.))
        .pb(px(2.))
        .truncate()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(look::muted())
        .child(text.into())
}

/// The role line under a workspace in the list.
fn workspace_subtitle(row: &Value) -> String {
    let role = role_label(row["role"].as_str().unwrap_or("member"));
    match row["memberCount"].as_u64() {
        Some(count) if count > 1 => format!("{count} members · {role}"),
        Some(_) => format!("Just you · {role}"),
        None if is_legacy_personal(row) => "Personal · Owner".into(),
        None => role.to_owned(),
    }
}

impl TeamCard {
    /// The selected workspace's list id while signed in: an organization id,
    /// or `personal` for the account's legacy personal workspace.
    pub(crate) fn selected_id(&self) -> Option<&str> {
        let (_, org) = self.owner.as_ref()?;
        Some(org.as_deref().unwrap_or(LEGACY_PERSONAL))
    }

    /// The selected organization; `None` in the legacy personal workspace.
    pub(crate) fn selected_org(&self) -> Option<&str> {
        self.owner.as_ref().and_then(|(_, org)| org.as_deref())
    }

    pub(super) fn open_settings_request(&mut self, cx: &mut Context<Self>) {
        self.switcher_open = false;
        cx.emit(Request {
            id: 0,
            method: OPEN_SETTINGS,
            params: Value::Null,
        });
        cx.notify();
    }

    /// Sidebar footer control. Both shells render it against the same authority and
    /// request queue as workspace administration; selecting a row never changes
    /// local identity. The menu opens upward from the bottom of the sidebar.
    pub fn switcher(view: &Entity<Self>, account: AccountMenu, cx: &App) -> AnyElement {
        let stacked = account.stacked;
        let state = view.read(cx);
        let entity = view.clone();
        let keyboard_entity = view.clone();
        let name = state.current_name();
        let seed = state.selected_id().unwrap_or("local").to_owned();
        let open = state.switcher_open;
        let waiting = state.incoming.rows.len();
        let tip = SharedString::from(match waiting {
            0 => format!("{name} · Switch workspace"),
            1 => format!("{name} · 1 invitation waiting"),
            n => format!("{name} · {n} invitations waiting"),
        });
        let badge = div()
            .relative()
            .child(avatar(&seed, &name, 20.))
            .when(waiting > 0, |badge| {
                badge.child(
                    div()
                        .absolute()
                        .top(px(-3.))
                        .right(px(-3.))
                        .size(px(8.))
                        .rounded_full()
                        .bg(kit::accent())
                        .border_1()
                        .border_color(s::sidebar_bg()),
                )
            });
        let control = div()
            .relative()
            .flex_none()
            .child(
                div()
                    .id("workspace-switcher")
                    .debug_selector(|| "workspace-switcher".into())
                    .role(Role::Button)
                    .aria_label(tip.clone())
                    .aria_expanded(open)
                    .tab_index(0)
                    .track_focus(&state.switcher_focus)
                    .map(|row| {
                        if stacked {
                            let side = px(crate::sidebar_controls::STACKED_SIZE);
                            row.size(side).justify_center()
                        } else {
                            row.h(px(28.)).pl(px(3.)).pr(px(4.)).gap(px(3.))
                        }
                    })
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(transparent_black())
                    .when(open, |row| row.bg(s::frame_bg()))
                    .hover(|row| row.bg(s::frame_bg()))
                    .focus_visible(|row| row.border_color(kit::accent()))
                    .when(!open, |row| {
                        if stacked {
                            crate::tooltip::TooltipExt::tip_beside(row, tip)
                        } else {
                            crate::tooltip::TooltipExt::tip_above(row, tip)
                        }
                    })
                    .child(badge)
                    .when(!stacked, |row| {
                        row.child(
                            crate::assets::icon("alt-arrow-up")
                                .size(px(10.))
                                .text_color(look::muted()),
                        )
                    })
                    .capture_key_down(move |event, _, cx| {
                        keyboard_entity.update(cx, |view, cx| view.switcher_key(event, cx))
                    })
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |view, cx| {
                            view.toggle_switcher(cx);
                            view.focus_switcher(window, cx);
                        })
                    }),
            )
            .child(Dialogs(view.clone(), Surface::Switcher));
        if !open {
            return control.into_any_element();
        }
        control
            .child(
                div().absolute().top_0().left_0().size_0().child(
                    gpui::deferred(
                        gpui::anchored()
                            .anchor(Anchor::BottomLeft)
                            .snap_to_window_with_margin(px(8.))
                            .child(Self::switcher_menu(view, account, cx).mb(px(6.))),
                    )
                    .priority(2),
                ),
            )
            .into_any_element()
    }

    fn switcher_menu(view: &Entity<Self>, account: AccountMenu, cx: &App) -> Stateful<Div> {
        let state = view.read(cx);
        let selected = state.selected_id();
        let invitations = state.invitation_rows(view, "switcher", true);
        let mut menu = kit::menu_surface()
            .id("workspace-switcher-menu")
            .role(Role::Menu)
            .w(px(if invitations.is_empty() { 248. } else { 312. }))
            .max_h(px(480.))
            .overflow_y_scroll()
            .p(px(4.));
        if let Some(identity) = account.identity.clone().or(account.email.clone()) {
            let email = account.email.clone().filter(|email| *email != identity);
            menu = menu
                .child(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(person(&identity, &identity, 26.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.))
                                        .line_height(px(16.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(look::text())
                                        .child(SensitiveText::new(identity)),
                                )
                                .when_some(email, |stack, email| {
                                    stack.child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.))
                                            .line_height(px(15.))
                                            .text_color(look::muted())
                                            .child(SensitiveText::new(email)),
                                    )
                                }),
                        ),
                )
                .child(kit::menu_separator());
        }
        if !invitations.is_empty() {
            menu = menu
                .child(caption(if invitations.len() == 1 {
                    "Invitation".to_owned()
                } else {
                    format!("{} invitations", invitations.len())
                }))
                .child(
                    div()
                        .mx(px(2.))
                        .mb(px(4.))
                        .rounded(px(look::RADIUS))
                        .border_1()
                        .border_color(look::hairline())
                        .bg(s::frame_bg().opacity(0.5))
                        .overflow_hidden()
                        .children(invitations),
                )
                .child(kit::menu_separator());
        }
        menu = menu.child(caption("Workspaces"));
        for (index, row) in state.workspaces.iter().enumerate() {
            let Some(id) = row["id"].as_str().map(str::to_owned) else {
                continue;
            };
            let active = selected == Some(id.as_str());
            let name = match (is_legacy_personal(row), account.identity.as_ref()) {
                (true, Some(identity)) if state.account_name.is_none() => identity.to_string(),
                _ => state.workspace_name(row),
            };
            let subtitle = workspace_subtitle(row);
            let entity = view.clone();
            let key_entity = view.clone();
            let key_id = id.clone();
            let highlighted = state.switcher_index == index;
            let shortcut = state
                .shortcuts
                .get(index)
                .filter(|combo| !combo.is_empty())
                .cloned();
            menu = menu.child(
                div()
                    .id(("workspace-menu-choice", index))
                    .role(Role::MenuItemRadio)
                    .aria_label(name.clone())
                    .aria_selected(active)
                    .tab_index(0)
                    .h(px(36.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(highlighted, |row| row.bg(s::frame_bg()))
                    .hover(|row| row.bg(s::frame_bg()))
                    .child(avatar(&id, &name, 22.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .line_height(px(15.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(look::text())
                                    .child(SensitiveText::new(name)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .line_height(px(14.))
                                    .text_color(look::muted())
                                    .child(subtitle),
                            ),
                    )
                    .when_some(shortcut, |row, combo| {
                        row.child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(look::muted())
                                .child(combo),
                        )
                    })
                    .child(div().size(px(14.)).flex_none().when(active, |slot| {
                        slot.child(
                            crate::assets::icon("check")
                                .size(px(13.))
                                .text_color(kit::accent()),
                        )
                    }))
                    .capture_key_down(move |event, _, cx| {
                        key_entity.update(cx, |view, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                && !event.is_held
                            {
                                let _ = view.select_workspace(key_id.clone(), cx);
                                cx.stop_propagation();
                            } else {
                                view.switcher_key(event, cx);
                            }
                        })
                    })
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |view, cx| {
                            view.select_workspace(id.clone(), cx);
                        })
                    }),
            );
        }
        if state.owner.is_none() {
            menu = menu.child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .child(look::note("Sign in to create or join a workspace.")),
            );
        } else if state.workspaces.is_empty() && !state.workspaces_loaded {
            menu = menu.child(
                div()
                    .px(px(8.))
                    .py(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(look::spinner("workspace-menu-loading", 13.))
                    .child(look::note("Loading workspaces…")),
            );
        } else if state.workspaces.is_empty() {
            menu = menu.child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .child(look::note("No workspaces yet. Create one to get started.")),
            );
        }
        if let Some(error) = state.error.as_ref().or(state.incoming.error.as_ref()) {
            let retry = view.clone();
            menu = menu.child(
                div()
                    .mx(px(2.))
                    .my(px(4.))
                    .px(px(8.))
                    .py(px(6.))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .bg(s::destructive_text().opacity(0.07))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(s::destructive_text())
                            .child(SensitiveText::new(error.clone())),
                    )
                    .child(
                        div()
                            .id("workspace-menu-retry")
                            .role(Role::Button)
                            .tab_index(0)
                            .flex_none()
                            .cursor_pointer()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look::text())
                            .child("Retry")
                            .on_click(move |_, _, cx| {
                                retry.update(cx, |view, cx| view.refresh_workspace_settings(cx))
                            }),
                    ),
            );
        }
        let settings_entity = view.clone();
        let create_entity = view.clone();
        let invite_entity = view.clone();
        let dismiss_entity = view.clone();
        let plan_entity = view.clone();
        let can_invite = state.can_invite() == Some(true);
        menu.when(state.owner.is_some() && state.available, |menu| {
            menu.child(
                kit::menu_item("workspace-menu-create", "plus", "Create workspace", false)
                    .on_click(move |_, _, cx| {
                        create_entity.update(cx, |view, cx| view.open_create(cx))
                    }),
            )
        })
        .child(kit::menu_separator())
        .when(can_invite, |menu| {
            menu.child(
                kit::menu_item(
                    "workspace-menu-invite",
                    "add-circle",
                    "Invite people",
                    false,
                )
                .on_click(move |_, _, cx| {
                    invite_entity.update(cx, |view, cx| view.invite_people(cx))
                }),
            )
        })
        .child(
            kit::menu_item(
                "workspace-menu-manage",
                "settings",
                "Workspace settings",
                false,
            )
            .on_click(move |_, _, cx| {
                settings_entity.update(cx, |view, cx| view.open_settings_request(cx))
            }),
        )
        .when_some(account.plan, |menu, (label, action)| {
            menu.child(
                kit::menu_item(
                    "workspace-menu-plan",
                    if account.upgrade { "star" } else { "cloud" },
                    label,
                    false,
                )
                .on_click(move |_, window, cx| {
                    plan_entity.update(cx, |view, cx| {
                        view.switcher_open = false;
                        cx.notify();
                    });
                    action(window, cx);
                }),
            )
        })
        .on_mouse_down_out(move |_, _, cx| {
            dismiss_entity.update(cx, |view, cx| {
                view.switcher_open = false;
                cx.notify();
            });
        })
    }
}

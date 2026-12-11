//! Workspace switcher and settings page presentation, on the shared settings
//! kit: double-card sections, `row_item` rows, status pills, selects and ⋯
//! menus built from `menu_surface`.
use super::style::{avatar, role_description, role_label};
use super::*;
use crate::cloud_settings::{
    kit::{self, Tone},
    style as cs,
};
use crate::palette::rgb;
use crate::shell::{FAINT, MUTED, TEXT};

const ROLES: [&str; 5] = ["member", "developer", "admin", "billing", "owner"];

fn workspace_kind(row: &Value) -> &'static str {
    match row["memberCount"].as_u64() {
        Some(count) if count > 1 => "Team",
        Some(_) => "Personal",
        None => "",
    }
}

fn workspace_subtitle(row: &Value) -> String {
    let role = role_label(row["role"].as_str().unwrap_or("member"));
    match workspace_kind(row) {
        "" => role.to_owned(),
        kind => format!("{kind} · {role}"),
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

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
}

/// A small caption inside a menu ("Workspaces").
fn menu_caption(text: impl Into<SharedString>) -> Div {
    div()
        .px(px(8.))
        .pt(px(4.))
        .pb(px(4.))
        .truncate()
        .text_size(px(11.))
        .text_color(rgb(MUTED))
        .child(text.into())
}

/// Anchors `menu` under the bottom-right corner of its parent.
fn drop_down(menu: impl IntoElement) -> Div {
    div().absolute().bottom_0().right_0().size_0().child(
        gpui::deferred(
            gpui::anchored()
                .anchor(Anchor::TopRight)
                .offset(point(px(0.), px(4.)))
                .snap_to_window_with_margin(px(8.))
                .child(menu),
        )
        .priority(2),
    )
}

/// The destructive counterpart of [`s::button`].
fn danger_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    s::button(id, label)
        .tab_index(0)
        .px(px(12.))
        .border_color(s::destructive_text().opacity(0.35))
        .text_color(s::destructive_text())
}

/// Inline error above the sections.
fn notice(text: impl Into<SharedString>) -> Div {
    let color = s::destructive_text();
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(s::CARD_RADIUS))
        .border_1()
        .border_color(color.opacity(0.3))
        .bg(color.opacity(0.06))
        .child(
            crate::assets::icon("danger-triangle")
                .size(px(13.))
                .mt(px(2.))
                .text_color(color),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(color)
                .child(text.into()),
        )
}

impl TeamCard {
    pub(super) fn selected_id(&self) -> Option<&str> {
        self.owner.as_ref().and_then(|(_, org)| org.as_deref())
    }

    fn open_settings_request(&mut self, cx: &mut Context<Self>) {
        self.switcher_open = false;
        cx.emit(Request {
            id: 0,
            method: OPEN_SETTINGS,
            params: Value::Null,
        });
        cx.notify();
    }

    fn toggle_menu(&mut self, key: String, cx: &mut Context<Self>) {
        self.menu = if self.menu.as_deref() == Some(key.as_str()) {
            None
        } else {
            Some(key)
        };
        cx.notify();
    }

    fn close_menu_on_outside(&self, menu: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let dismiss = cx.entity().downgrade();
        menu.on_mouse_down_out(move |_, _, cx| {
            let _ = dismiss.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            });
        })
    }

    /// Sidebar footer control. Both shells render it against the same authority and
    /// request queue as workspace administration; selecting a row never changes
    /// local identity. The menu opens upward from the bottom of the sidebar.
    pub fn switcher(view: &Entity<Self>, account: AccountMenu, cx: &App) -> AnyElement {
        let state = view.read(cx);
        let entity = view.clone();
        let keyboard_entity = view.clone();
        let name = state.current_name();
        let seed = state.selected_id().unwrap_or("local").to_owned();
        let open = state.switcher_open;
        let tip = SharedString::from(format!("{name} · Switch workspace"));
        let mut control = div().relative().flex_none().child(
            div()
                .id("workspace-switcher")
                .debug_selector(|| "workspace-switcher".into())
                .role(Role::Button)
                .aria_label(tip.clone())
                .aria_expanded(open)
                .tab_index(0)
                .track_focus(&state.switcher_focus)
                .h(px(28.))
                .pl(px(3.))
                .pr(px(4.))
                .flex()
                .items_center()
                .gap(px(3.))
                .rounded(px(8.))
                .cursor_pointer()
                .border_1()
                .border_color(transparent_black())
                .when(open, |row| row.bg(s::frame_bg()))
                .hover(|row| row.bg(s::frame_bg()))
                .focus_visible(|row| row.border_color(kit::accent()))
                .when(!open, |row| crate::tooltip::TooltipExt::tip_above(row, tip))
                .child(avatar(&seed, &name, 20.))
                .child(
                    crate::assets::icon("alt-arrow-up")
                        .size(px(10.))
                        .text_color(rgb(FAINT)),
                )
                .capture_key_down(move |event, _, cx| {
                    keyboard_entity.update(cx, |view, cx| view.switcher_key(event, cx))
                })
                .on_click(move |_, window, cx| {
                    entity.update(cx, |view, cx| {
                        view.toggle_switcher(cx);
                        view.focus_switcher(window, cx);
                    })
                }),
        );
        if state.create_open {
            control = control.child(Self::create_dialog(view, cx));
        }
        if open {
            control = control.child(
                div().absolute().top_0().left_0().size_0().child(
                    gpui::deferred(
                        gpui::anchored()
                            .anchor(Anchor::BottomLeft)
                            .snap_to_window_with_margin(px(8.))
                            .child(Self::switcher_menu(view, account, cx).mb(px(6.))),
                    )
                    .priority(2),
                ),
            );
        }
        control.into_any_element()
    }

    /// Name a new workspace without leaving the current page. Lives beside the
    /// sidebar switcher, which is mounted whenever an account is signed in.
    fn create_dialog(view: &Entity<Self>, cx: &App) -> AnyElement {
        use crate::remote_access_style as r;
        let state = view.read(cx);
        let creating = matches!(state.pending, Some((_, Kind::Create)));
        let escape = view.clone();
        let cancel = view.clone();
        let confirm = view.clone();
        let body = r::dialog_body()
            .child(
                s::field()
                    .border_color(s::card_border())
                    .child(state.name.clone()),
            )
            .when_some(state.error.clone(), |body, error| {
                body.child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(s::destructive_text())
                        .child(error),
                )
            });
        let footer = r::dialog_footer()
            .child(
                kit::quiet_button("workspace-create-cancel", "Cancel")
                    .on_click(move |_, _, cx| cancel.update(cx, |view, cx| view.close_create(cx))),
            )
            .child(
                kit::primary_button(
                    "workspace-create-confirm",
                    if creating { "Creating…" } else { "Create" },
                    state.pending.is_none(),
                )
                .on_click(move |_, _, cx| confirm.update(cx, |view, cx| view.create_team(cx))),
            );
        r::Modal(
            r::dialog_panel(
                "workspace-create-dialog",
                "Create workspace",
                "Share projects, connections and billing with your team. You can invite people next.",
            )
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    escape.update(cx, |view, cx| view.close_create(cx));
                    cx.stop_propagation();
                }
            })
            .child(body)
            .child(footer)
            .into_any_element(),
        )
        .into_any_element()
    }

    fn switcher_menu(view: &Entity<Self>, account: AccountMenu, cx: &App) -> Stateful<Div> {
        let state = view.read(cx);
        let selected = state.selected_id();
        let mut menu = kit::menu_surface()
            .id("workspace-switcher-menu")
            .role(Role::Menu)
            .w(px(if state.incoming.rows.is_empty() {
                280.
            } else {
                326.
            }))
            .max_h(px(480.))
            .overflow_y_scroll();
        if let Some(identity) = account.identity.clone().or(account.email.clone()) {
            let email = account.email.clone().filter(|email| *email != identity);
            menu = menu
                .child(
                    div()
                        .px(px(8.))
                        .pt(px(6.))
                        .pb(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .size(px(28.))
                                .flex_none()
                                .rounded_full()
                                .bg(s::frame_bg())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT))
                                .child(
                                    identity
                                        .chars()
                                        .next()
                                        .map(|c| c.to_uppercase().to_string())
                                        .unwrap_or_default(),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(s::title_text(identity).truncate())
                                .when_some(email, |stack, email| {
                                    stack.child(s::description_text(email).truncate())
                                }),
                        ),
                )
                .child(kit::menu_separator());
        }
        if !state.incoming.rows.is_empty() {
            menu = menu
                .child(menu_caption("Invitations"))
                .child(state.invitation_rows(view, "switcher"))
                .child(kit::menu_separator());
        }
        menu = menu.child(menu_caption("Workspaces"));
        if state.owner.is_some() {
            let personal_entity = view.clone();
            let active = selected.is_none();
            menu = menu.child(
                div()
                    .id("workspace-menu-personal")
                    .role(Role::MenuItemRadio)
                    .aria_label("Personal")
                    .aria_selected(active)
                    .tab_index(0)
                    .h(px(40.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(state.switcher_index == 0, |row| row.bg(s::frame_bg()))
                    .hover(|row| row.bg(s::frame_bg()))
                    .child(avatar("personal", "Personal", 24.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(s::title_text("Personal").truncate())
                            .child(s::description_text("Just you · on this computer").truncate()),
                    )
                    .child(div().size(px(16.)).flex_none().when(active, |slot| {
                        slot.child(
                            crate::assets::icon("check")
                                .size(px(13.))
                                .text_color(kit::accent()),
                        )
                    }))
                    .on_click(move |_, _, cx| {
                        personal_entity.update(cx, |view, cx| {
                            view.select_personal(cx);
                        });
                    }),
            );
        }
        for (index, row) in state.workspaces.iter().enumerate() {
            let Some(id) = row["id"].as_str().map(str::to_owned) else {
                continue;
            };
            let active = selected == Some(id.as_str());
            let name = row["name"].as_str().unwrap_or("Workspace").to_owned();
            let subtitle = workspace_subtitle(row);
            let entity = view.clone();
            let key_entity = view.clone();
            let key_id = id.clone();
            let highlighted = state.switcher_index == index + state.personal_offset();
            menu = menu.child(
                div()
                    .id(("workspace-menu-choice", index))
                    .role(Role::MenuItemRadio)
                    .aria_label(name.clone())
                    .aria_selected(active)
                    .tab_index(0)
                    .h(px(40.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(highlighted, |row| row.bg(s::frame_bg()))
                    .hover(|row| row.bg(s::frame_bg()))
                    .child(avatar(&id, &name, 24.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(s::title_text(name).truncate())
                            .child(s::description_text(subtitle).truncate()),
                    )
                    .child(div().size(px(16.)).flex_none().when(active, |slot| {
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
                                view.select_workspace(key_id.clone(), cx);
                                cx.stop_propagation();
                            } else {
                                view.switcher_key(event, cx);
                            }
                        })
                    })
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |view, cx| view.select_workspace(id.clone(), cx))
                    }),
            );
        }
        if state.owner.is_none() {
            menu = menu.child(menu_caption("Sign in to create or join a workspace."));
        } else if state.workspaces.is_empty() && !state.workspaces_loaded {
            menu = menu.child(menu_caption("Loading workspaces…"));
        }
        if let Some(error) = state.error.as_ref().or(state.incoming.error.as_ref()) {
            menu = menu.child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .text_color(s::destructive_text())
                    .child(error.clone()),
            );
        }
        let settings_entity = view.clone();
        let create_entity = view.clone();
        let dismiss_entity = view.clone();
        let plan_entity = view.clone();
        menu.when(state.owner.is_some() && state.available, |menu| {
            menu.child(
                kit::menu_item("workspace-menu-create", "plus", "Create workspace", false)
                    .on_click(move |_, _, cx| {
                        create_entity.update(cx, |view, cx| view.open_create(cx))
                    }),
            )
        })
        .child(kit::menu_separator())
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

    fn confirmation_for(
        &self,
        methods_here: &[&str],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (question, method, body) = self.confirmation.clone()?;
        if !methods_here.contains(&method) {
            return None;
        }
        let destructive = method == methods::CLOUD_WORKSPACE_DELETION_REQUEST
            || method == methods::CLOUD_WORKSPACE_CLEANUP
            || body.get("role").is_some_and(Value::is_null);
        let confirm = if destructive {
            danger_button("workspace-confirm-change", "Confirm")
        } else {
            kit::primary_button("workspace-confirm-change", "Confirm", true)
        };
        Some(
            s::row(false)
                .flex_nowrap()
                .bg(s::frame_bg().opacity(0.5))
                .child(
                    crate::assets::icon(if destructive {
                        "danger-triangle"
                    } else {
                        "info-circle"
                    })
                    .size(px(14.))
                    .flex_none()
                    .text_color(if destructive {
                        s::destructive_text()
                    } else {
                        rgb(MUTED).into()
                    }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(rgb(TEXT))
                        .child(question),
                )
                .child(
                    kit::quiet_button("workspace-cancel-change", "Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.confirmation = None;
                            cx.notify();
                        },
                    )),
                )
                .child(confirm.on_click(
                    cx.listener(move |this, _, _, cx| this.mutate(method, body.clone(), cx)),
                ))
                .into_any_element(),
        )
    }

    fn overview_section(&self, role: &str, cx: &mut Context<Self>) -> Div {
        let name = self.current_name();
        let seed = self.selected_id().unwrap_or("local").to_owned();
        let members = self.data["members"]
            .as_array()
            .filter(|_| matches!(role, "owner" | "admin"))
            .map(|members| plural(members.len(), "member", "members"))
            .unwrap_or_default();
        let mut card = div().flex().flex_col().child(
            s::row(true)
                .flex_nowrap()
                .gap(px(12.))
                .child(avatar(&seed, &name, 36.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT))
                                .child(name),
                        )
                        .when(!members.is_empty(), |v| {
                            v.child(s::description_text(members))
                        }),
                )
                .when(!role.is_empty(), |row| {
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(kit::pill(role_label(role), Tone::Neutral))
                            .child(kit::info_tip(role_label(role), role_description(role))),
                    )
                }),
        );
        if matches!(role, "owner" | "admin") {
            card = card.child(
                s::row(false)
                    .flex_nowrap()
                    .child(div().flex_1().min_w_0().child(s::title_text("Name")))
                    .child(s::field().border_color(s::card_border()).flex_none().w(px(220.)).child(
                        div().flex_1().min_w_0().child(self.rename.clone()),
                    ))
                    .child(s::button("workspace-rename", "Rename").tab_index(0).on_click(
                        cx.listener(|view, _, _, cx| {
                            let name = view.rename.read(cx).value(cx).trim().to_owned();
                            if name.is_empty() {
                                return;
                            }
                            view.admin_request(methods::CLOUD_WORKSPACE_NAME_UPDATE, json!({"name":name,"expectedName":view.current_name(),"idempotencyKey":format!("workspace-rename:{}",uuid::Uuid::new_v4()),"reason":"Renamed in workspace settings"}), cx);
                        }),
                    )),
            );
        }
        if let Some(id) = self.data["membershipId"].as_str().map(str::to_owned) {
            card = card.child(kit::row_item(
                false,
                None,
                "Membership",
                "",
                Some(
                    danger_button("workspace-leave", "Leave workspace")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.preview_member(
                                "Leave this workspace? Your running work stops and you lose access."
                                    .into(),
                                json!({"membershipId": id, "role": null}),
                                cx,
                            );
                        }))
                        .into_any_element(),
                ),
            ));
            if self.confirming_departure() {
                card = card
                    .children(self.confirmation_for(&[methods::CLOUD_WORKSPACE_MEMBER_UPDATE], cx));
            }
        }
        kit::section(
            "Workspace",
            "Projects, connections and billing are shared with everyone here. Chats stay private to whoever started them unless they share.",
            None,
            card,
        )
    }

    /// Role select for one member. Its menu also holds removal, so each row
    /// keeps a single control.
    fn role_select(
        &self,
        index: usize,
        id: &str,
        current: &str,
        owner: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("role:{id}");
        let open = self.menu.as_deref() == Some(key.as_str());
        let mut select = div().relative().flex_none().child(
            kit::select_trigger(("member-role-select", index), role_label(current), open)
                .w(px(120.))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_menu(key.clone(), cx))),
        );
        if !open {
            return select.into_any_element();
        }
        let mut menu = kit::menu_surface()
            .id(("member-role-menu", index))
            .role(Role::Menu)
            .w(px(272.));
        for choice in ROLES {
            if choice == "owner" && !owner {
                continue;
            }
            let selected = choice == current;
            let id = id.to_owned();
            menu = menu.child(
                kit::select_option(
                    SharedString::from(format!("member-role-{index}-{choice}")),
                    role_label(choice),
                    role_description(choice),
                    selected,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    if !selected {
                        this.preview_member(
                            format!(
                                "Change this member's role to {}?",
                                role_label(choice).to_lowercase()
                            ),
                            json!({"membershipId":id,"role":choice}),
                            cx,
                        );
                    }
                    cx.notify();
                })),
            );
        }
        let remove_id = id.to_owned();
        menu = menu.child(kit::menu_separator()).child(
            kit::menu_item(
                ("workspace-remove-member", index),
                "trash-bin-minimalistic",
                "Remove from workspace",
                true,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                this.preview_member(
                    "Remove this member? Their running work stops and they lose access.".into(),
                    json!({"membershipId":remove_id,"role":null}),
                    cx,
                );
                cx.notify();
            })),
        );
        let menu = self.close_menu_on_outside(menu, cx);
        select = select.child(drop_down(menu));
        select.into_any_element()
    }

    /// A ⋯ button opening row actions.
    fn row_menu(
        &self,
        key: String,
        id: SharedString,
        label: &'static str,
        items: Vec<(SharedString, &'static str, &'static str, bool, Value)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.menu.as_deref() == Some(key.as_str());
        let toggle = key.clone();
        let mut trigger = div().relative().flex_none().child(
            cs::icon_button(id.clone(), "more-horizontal", label, false, false)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_menu(toggle.clone(), cx))),
        );
        if open {
            let mut menu = kit::menu_surface()
                .id(SharedString::from(format!("{id}-menu")))
                .role(Role::Menu);
            for (item_id, glyph, text, danger, action) in items {
                menu = menu.child(kit::menu_item(item_id, glyph, text, danger).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.row_action(action.clone(), cx);
                        cx.notify();
                    }),
                ));
            }
            let menu = self.close_menu_on_outside(menu, cx);
            trigger = trigger.child(drop_down(menu));
        }
        trigger.into_any_element()
    }

    /// Runs a ⋯ menu choice for an invitation or cloud machine.
    fn row_action(&mut self, action: Value, cx: &mut Context<Self>) {
        if let Some(id) = action["revoke"].as_str() {
            self.mutate(
                methods::CLOUD_WORKSPACE_INVITE_REVOKE,
                json!({"invitationId":id}),
                cx,
            );
        } else if let Some(id) = action["resend"].as_str() {
            self.mutate(
                methods::CLOUD_WORKSPACE_INVITE_RESEND,
                json!({"invitationId":id}),
                cx,
            );
        } else if let Some(cleanup) = action.get("cleanup") {
            let label = cleanup["label"].as_str().unwrap_or("Change");
            let mut body = cleanup.clone();
            if let Some(object) = body.as_object_mut() {
                object.remove("label");
            }
            self.confirmation = Some((
                format!(
                    "{label} this machine? Retained data keeps incurring storage costs until it's deleted."
                ),
                methods::CLOUD_WORKSPACE_CLEANUP,
                body,
            ));
        }
    }

    fn members_section(&self, role: &str, cx: &mut Context<Self>) -> Div {
        let admin = matches!(role, "owner" | "admin");
        let owner = role == "owner";
        let members = self.data["members"].as_array().cloned().unwrap_or_default();
        let invitations: Vec<_> = self.data["invitations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|invitation| invitation["state"] == "pending")
            .collect();
        let mut card = div().flex().flex_col();
        if !admin && members.is_empty() {
            card = card.child(kit::row_item(
                true,
                Some(kit::icon_tile("tool-agent", 28.).into_any_element()),
                "Owners and admins manage members",
                "",
                None,
            ));
            return kit::section("Members", "", None, card);
        }
        let mut first = true;
        if admin {
            card = card.child(
                s::row(true)
                    .flex_nowrap()
                    .child(
                        s::field()
                            .border_color(s::card_border())
                            .child(div().flex_1().min_w_0().child(self.email.clone())),
                    )
                    .child(
                        kit::primary_button("workspace-invite", "Invite", true).on_click(
                            cx.listener(|this, _, _, cx| {
                                let email = this.email.read(cx).value(cx).trim().to_owned();
                                if !email.is_empty() {
                                    this.mutate(
                                        methods::CLOUD_WORKSPACE_INVITE,
                                        json!({"email":email}),
                                        cx,
                                    );
                                }
                            }),
                        ),
                    ),
            );
            first = false;
        }
        for (index, member) in members.iter().enumerate() {
            let id = member["id"].as_str().unwrap_or_default().to_owned();
            let current = member["role"].as_str().unwrap_or("member").to_owned();
            let email = member["email"].as_str().unwrap_or("").to_owned();
            let name = member["displayName"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if email.is_empty() {
                        "Workspace member".into()
                    } else {
                        email.clone()
                    }
                });
            let editable = admin && (owner || current != "owner");
            let trailing = if editable {
                self.role_select(index, &id, &current, owner, cx)
            } else {
                kit::pill(role_label(&current), Tone::Neutral).into_any_element()
            };
            card = card.child(kit::row_item(
                first,
                Some(avatar(&id, &name, 28.).into_any_element()),
                name.clone(),
                if email == name { String::new() } else { email },
                Some(trailing),
            ));
            first = false;
        }
        for (index, invitation) in invitations.iter().enumerate() {
            let id = invitation["id"].as_str().unwrap_or_default().to_owned();
            let email = invitation["email"]
                .as_str()
                .unwrap_or("Pending invitation")
                .to_owned();
            let mut trailing = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(kit::pill("Invited", Tone::Attention));
            if admin {
                trailing = trailing.child(self.row_menu(
                    format!("invite:{id}"),
                    SharedString::from(format!("workspace-invite-actions-{index}")),
                    "Invitation actions",
                    vec![
                        (
                            SharedString::from(format!("workspace-resend-invite-{index}")),
                            "refresh",
                            "Resend invitation",
                            false,
                            json!({"resend":id}),
                        ),
                        (
                            SharedString::from(format!("workspace-revoke-invite-{index}")),
                            "close-circle",
                            "Cancel invitation",
                            true,
                            json!({"revoke":id}),
                        ),
                    ],
                    cx,
                ));
            }
            card = card.child(kit::row_item(
                first,
                Some(avatar(&email, &email, 28.).opacity(0.55).into_any_element()),
                email,
                "Joins as member",
                Some(trailing.into_any_element()),
            ));
            first = false;
        }
        if !self.confirming_departure()
            && let Some(confirm) =
                self.confirmation_for(&[methods::CLOUD_WORKSPACE_MEMBER_UPDATE], cx)
        {
            card = card.child(confirm);
        }
        let mut count = plural(members.len(), "member", "members");
        if !invitations.is_empty() {
            count.push_str(&format!(" · {} invited", invitations.len()));
        }
        kit::section(
            "Members",
            "Members are free on standard plans.",
            Some(s::description_text(count).into_any_element()),
            card,
        )
    }

    fn workspaces_section(&self, cx: &mut Context<Self>) -> Div {
        let selected = self.selected_id().map(str::to_owned);
        let mut card = div().flex().flex_col();
        for (index, workspace) in self.workspaces.clone().into_iter().enumerate() {
            let Some(id) = workspace["id"].as_str().map(str::to_owned) else {
                continue;
            };
            let name = workspace["name"].as_str().unwrap_or("Workspace").to_owned();
            let active = selected.as_deref() == Some(id.as_str());
            let trailing = if active {
                kit::pill("Current", Tone::Ready).into_any_element()
            } else {
                s::button(("workspace-switch", index), "Switch")
                    .tab_index(0)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_workspace(id.clone(), cx);
                    }))
                    .into_any_element()
            };
            card = card.child(kit::row_item(
                index == 0,
                Some(avatar(workspace["id"].as_str().unwrap_or(""), &name, 28.).into_any_element()),
                name,
                workspace_subtitle(&workspace),
                Some(trailing),
            ));
        }
        if self.available {
            card = card.child(
                s::row(self.workspaces.is_empty()).child(
                    kit::quiet_button("workspace-create-open", "Create workspace")
                        .on_click(cx.listener(|view, _, _, cx| view.open_create(cx))),
                ),
            );
        }
        let listing = matches!(self.pending, Some((_, Kind::List)));
        let refresh = kit::quiet_button(
            "workspace-team-refresh",
            if listing { "Loading…" } else { "Refresh" },
        )
        .on_click(cx.listener(|this, _, _, cx| this.refresh_workspace_settings(cx)))
        .into_any_element();
        kit::section(
            "Your workspaces",
            "Switch from the bottom of the sidebar or with Cmd+Option+W (Ctrl+Alt+W). Drafts and running chats stay with their workspace.",
            Some(refresh),
            card,
        )
    }

    fn resources_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        let resources = self.data["resources"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if resources.is_empty() {
            return None;
        }
        let mut card = div().flex().flex_col();
        for (index, resource) in resources.into_iter().enumerate() {
            let id = resource["resourceId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let state = resource["state"].as_str().unwrap_or("unknown").to_owned();
            let created = resource["createdAt"]
                .as_i64()
                .and_then(chrono::DateTime::from_timestamp_millis)
                .map(|date| format!("Created {}", date.format("%b %d")))
                .unwrap_or_default();
            let cost = resource["providerCostMicros"]
                .as_i64()
                .map(|micros| format!("${:.2} so far", micros as f64 / 1_000_000.));
            let subtitle = [Some(created), cost]
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let tone = match state.as_str() {
                "ready" => Tone::Ready,
                "paused" | "archived" => Tone::Neutral,
                "failed" | "error" => Tone::Error,
                _ => Tone::Progress,
            };
            let mut label = state.replace('_', " ");
            if let Some(first) = label.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            let mut items = vec![];
            for (action, text, glyph, danger) in [
                ("pause", "Pause", "pause", false),
                ("archive", "Archive", "archive", false),
                ("delete", "Delete", "trash-bin-minimalistic", true),
            ] {
                if action == "pause" && state != "ready"
                    || action == "archive" && !matches!(state.as_str(), "ready" | "paused")
                {
                    continue;
                }
                items.push((
                    SharedString::from(format!("workspace-resource-{index}-{action}")),
                    glyph,
                    text,
                    danger,
                    json!({"cleanup":{"label":text,"resourceId":id,"action":action,"idempotencyKey":uuid::Uuid::new_v4().to_string()}}),
                ));
            }
            let trailing = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(kit::pill(label, tone))
                .child(self.row_menu(
                    format!("machine:{id}"),
                    SharedString::from(format!("workspace-resource-actions-{index}")),
                    "Computer actions",
                    items,
                    cx,
                ));
            card = card.child(kit::row_item(
                index == 0,
                Some(kit::icon_tile("cloud", 28.).into_any_element()),
                "Cloud computer",
                subtitle,
                Some(trailing.into_any_element()),
            ));
        }
        if let Some(confirm) = self.confirmation_for(&[methods::CLOUD_WORKSPACE_CLEANUP], cx) {
            card = card.child(confirm);
        }
        Some(kit::section(
            "Cloud computers",
            "Cloud computers billed to this workspace. Costs can take a few minutes to appear.",
            None,
            card,
        ))
    }

    fn danger_section(&self, cx: &mut Context<Self>) -> Div {
        let status = self
            .administration
            .get(methods::CLOUD_WORKSPACE_DELETION)
            .and_then(|status| status["deletion"]["state"].as_str())
            .map(|state| state.replace('_', " "));
        let mut card = div().flex().flex_col().child(kit::row_item(
            true,
            None,
            "Delete workspace",
            status
                .map(|status| format!("Deletion {status}"))
                .unwrap_or_else(|| "Cancels billing and removes workspace data.".into()),
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(kit::quiet_button("workspace-deletion-status", "Check status").on_click(
                        cx.listener(|view, _, _, cx| {
                            view.admin_request(methods::CLOUD_WORKSPACE_DELETION, json!({}), cx)
                        }),
                    ))
                    .child(danger_button("workspace-delete-preview", "Delete…").on_click(cx.listener(
                        |view, _, _, cx| view.admin_request(methods::CLOUD_WORKSPACE_DELETION_REQUEST, json!({"previewOnly":true,"idempotencyKey":format!("workspace-delete-preview:{}",uuid::Uuid::new_v4()),"reason":"Review deletion from workspace settings"}), cx),
                    )))
                    .into_any_element(),
            ),
        ));
        if let Some(confirm) =
            self.confirmation_for(&[methods::CLOUD_WORKSPACE_DELETION_REQUEST], cx)
        {
            card = card.child(confirm);
        }
        kit::section(
            "Danger zone",
            "Only owners can delete a workspace. Deleting cancels the subscription, stops its cloud computers and removes workspace data. Billing history and any outstanding balance remain.",
            None,
            card,
        )
    }
}

impl Render for TeamCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.reset_inputs {
            self.email = cx.new(|cx| TextInput::new("Email address", window, cx));
            (self.name, self._name_submit) = Self::name_input(window, cx);
            self.rename = cx.new(|cx| TextInput::new("Workspace name", window, cx));
            self.automation = automation::Form::new(window, cx);
            self.reset_inputs = false;
        }
        let mut page = div().flex().flex_col().gap(px(kit::SECTION_GAP)).w_full();
        if self.owner.is_none() {
            return page
                .child(kit::section(
                    "Workspace",
                    "",
                    None,
                    kit::empty_state(
                        "tool-agent",
                        "Sign in to use workspaces",
                        "Share projects, connections and billing with your team.",
                        None,
                    ),
                ))
                .into_any_element();
        }
        if let Some(error) = self.error.as_ref().or(self.incoming.error.as_ref()) {
            page = page.child(notice(error.clone()));
        }
        if self.needs_team() && !self.available {
            return page
                .child(kit::section(
                    "Workspace",
                    "",
                    None,
                    kit::empty_state(
                        "tool-agent",
                        "Team workspaces aren't available yet",
                        "This server hasn't turned on team workspaces. You can keep working in Personal.",
                        None,
                    ),
                ))
                .into_any_element();
        }
        if self.needs_team() {
            let create = kit::primary_button(
                "workspace-create-open",
                "Create workspace",
                self.pending.is_none(),
            )
            .on_click(cx.listener(|view, _, _, cx| view.open_create(cx)))
            .into_any_element();
            return page
                .when_some(self.pending_invitations(cx), |page, section| {
                    page.child(section)
                })
                .child(kit::section(
                    "Workspace",
                    "",
                    None,
                    kit::empty_state(
                        "tool-agent",
                        "No team workspaces yet",
                        "Create one to share projects, connections and billing with your team.",
                        Some(create),
                    ),
                ))
                .into_any_element();
        }
        if let Some(invitations) = self.pending_invitations(cx) {
            page = page.child(invitations);
        }
        let role = self.data["role"]
            .as_str()
            .or_else(|| {
                let selected = self.selected_id()?;
                self.workspaces.iter().find(|row| row["id"] == selected)?["role"].as_str()
            })
            .unwrap_or("")
            .to_owned();
        let admin = matches!(role.as_str(), "owner" | "admin");
        page = page.child(self.overview_section(&role, cx));
        if !role.is_empty() {
            page = page.child(self.members_section(&role, cx));
        }
        if let Some(defaults) = self.defaults_section(admin, cx) {
            page = page.child(defaults);
        }
        page = page.child(self.workspaces_section(cx));
        if admin {
            if let Some(resources) = self.resources_section(cx) {
                page = page.child(resources);
            }
        }
        if matches!(role.as_str(), "owner" | "admin" | "developer" | "member") {
            page = page.child(self.automation_controls(cx));
        }
        if role == "owner" {
            page = page.child(self.danger_section(cx));
        }
        page.into_any_element()
    }
}
